//! Drawing a scene with wgpu: WebGPU or WebGL2 in the browser, Vulkan, Metal
//! or DX12 natively.
//!
//! Layers, back to front, over the same node positions:
//!
//! - **Edges** are a line list: the edge buffer holds `src, dst` per edge as
//!   indexes into the position buffers, so the edges are uploaded once and a
//!   layout step re-uploads only the positions (8 bytes a node).
//! - **Edge marks** (URSA-27, [`crate::marks`]) are instanced quads over the
//!   lines and under the nodes: the edges drawn as wide as their weight, and
//!   the arrowheads of directed ones, few of either. Where every edge is
//!   drawn by weight the line list is not drawn.
//! - **Nodes** are instanced quads, one per node, each shaded as a disc of the
//!   node's radius in pixels (so nodes keep their size as the view zooms),
//!   with a halo or rings from the node's flags ([`crate::highlight::flag`]).
//! - **Highlighted edges** are instanced quads too, one per edge, a width in
//!   pixels wide with round ends, in the theme's highlight colour.
//! - **Nodes in front** (selected, hovered, highlighted, a route's end): the
//!   node shader again, over a small buffer of those nodes alone.
//!
//! While a highlight is set, the edges and the nodes not in front draw at
//! the dim level (one uniform): the edges' ink that much fainter, the nodes
//! that far from the background's colour to their own, still opaque.
//!
//! Positions are two vertex buffers, `x` and `y`, exactly as the layout holds
//! them, so an upload copies them without interleaving. Flags are a buffer
//! of their own (four bytes a node, the flags byte first: a vertex buffer's
//! stride is a multiple of four), so a selection uploads a few bytes and
//! never the styles. A highlighted edge is its two ends' positions (16
//! bytes) and a node in front its position, radius, colour and flags (20
//! bytes), gathered again when the positions change: an instance cannot
//! index the position buffers, and WebGL2 has no storage buffer to stand
//! in. They are few, so a frame with a highlight draws a few more
//! instances, not every node twice. Everything is a vertex or index
//! buffer, never a storage buffer.
//!
//! The scene changes in place (#441). The node and edge buffers are
//! append-only: [`Renderer::resize`] makes room by doubling, copying what a
//! buffer held on the GPU, so growing uploads nothing; then
//! [`Renderer::write_nodes`] and [`Renderer::write_edges`] write only the
//! slots that changed. Taking nodes or edges off the end is a shorter draw
//! range. A removed edge keeps its slot as a line from its source to itself,
//! which draws nothing.
//!
//! The edges are drawn in the order they are in the buffer, and a frame may
//! draw only the first of them ([`Renderer::draw_prefix`]): what the view
//! does while it moves, to keep to its frame budget ([`crate::budget`]).
//! The caller puts the edges in importance order for that
//! ([`Renderer::edge_buffer`], [`Renderer::replace_edges`]); every edge has
//! the same ink, so the order does not change a frame that draws them all.
//! Such a frame may draw only some of the nodes too: the caller gathers
//! them into a buffer of their own ([`Renderer::set_some_nodes`]), as the
//! nodes in front are, because an instance cannot be drawn by index.
//!
//! Everything under the highlighted edges (the background, the edges and
//! the nodes not in front) can also be drawn in slices into a texture the
//! size of the canvas ([`Renderer::draw_slice`]), which a frame then draws
//! in their place ([`Under`]): texel for texel at the camera it was drawn
//! for, and moved and scaled at another ([`crate::refine`]). It is the one
//! render target besides the canvas, made when first needed and destroyed
//! with the renderer or by [`Renderer::release_detail`].

use std::borrow::Cow;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};

use crate::budget::prefix_alpha;
use crate::field::{Lattice, Tone};
use crate::field_render::{Edges, FieldRenderer, Look};
use crate::highlight::{
    DIM_LEVEL, HIGHLIGHT_WIDTH, MARK_REACH, MIN_FRONT_RADIUS, OTHER_CASING, OTHER_GAP, OTHER_LEAST,
    OTHER_WIDTH,
};
use crate::marks::EdgeMark;
use crate::pace::{ready, Pace};
use crate::scene::{rgba, Camera, NodeStyle, Theme};

/// The camera and the colours, as the shaders read them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    center: [f32; 2],
    /// Clip units per world unit, x and y.
    scale: [f32; 2],
    /// Clip units per pixel, x and y.
    pixel: [f32; 2],
    edge_alpha: f32,
    /// Multiplies every node's radius (see [`node_radius_scale`]).
    radius_scale: f32,
    /// The edges' ink, straight (not premultiplied) RGBA.
    edge_color: [f32; 4],
    highlight_color: [f32; 4],
    selection_color: [f32; 4],
    pin_color: [f32; 4],
    /// Another client's dashed rings ([`crate::highlight::flag::OTHER`]).
    agent_color: [f32; 4],
    /// A preview's ghosts ([`Renderer::set_ghost`]).
    ghost_color: [f32; 4],
    /// What a dimmed node fades toward.
    background: [f32; 4],
    /// How strongly the edges and the nodes not in front are drawn: 1, or
    /// the dim level while a highlight is set.
    dim_rest: f32,
    /// How strongly a node flagged dimmed is drawn.
    dim_level: f32,
    /// A highlighted edge's width in pixels.
    highlight_width: f32,
    /// The least radius of a node in front, in pixels.
    min_front_radius: f32,
    /// Where the detail texture is drawn: its half-size in clip units, x
    /// and y, then its centre. `1, 1, 0, 0` covers the canvas.
    detail: [f32; 4],
    /// Canvas pixels in a CSS pixel; how far the edges are drawn as a field
    /// of dots ([`crate::field`]), 0 to 1; then two unused.
    ratio: [f32; 4],
}

/// The flag bits and mark sizes, as WGSL constants: the shader's copy of
/// [`crate::highlight`].
fn shader_source() -> String {
    use crate::highlight::flag;
    let marked = flag::FRONT | flag::PINNED;
    format!(
        "const SELECTED: u32 = {}u;\nconst HOVERED: u32 = {}u;\nconst PINNED: u32 = {}u;\n\
         const DIMMED: u32 = {}u;\nconst HIGHLIGHTED: u32 = {}u;\nconst HIDDEN: u32 = {}u;\n\
         const SEED: u32 = {}u;\nconst OTHER: u32 = {}u;\nconst FRONT: u32 = {}u;\n\
         const MARKED: u32 = {}u;\nconst MARK_REACH: f32 = {:?};\nconst OTHER_GAP: f32 = {:?};\n\
         const OTHER_LEAST: f32 = {:?};\nconst OTHER_WIDTH: f32 = {:?};\nconst OTHER_CASING: f32 = {:?};\n{SHADER}",
        flag::SELECTED,
        flag::HOVERED,
        flag::PINNED,
        flag::DIMMED,
        flag::HIGHLIGHTED,
        flag::HIDDEN,
        flag::SEED,
        flag::OTHER,
        flag::FRONT,
        marked,
        MARK_REACH,
        OTHER_GAP,
        OTHER_LEAST,
        OTHER_WIDTH,
        OTHER_CASING,
    )
}

const SHADER: &str = r#"
struct Uniforms {
    center: vec2<f32>,
    scale: vec2<f32>,
    pixel: vec2<f32>,
    edge_alpha: f32,
    radius_scale: f32,
    edge_color: vec4<f32>,
    highlight_color: vec4<f32>,
    selection_color: vec4<f32>,
    pin_color: vec4<f32>,
    agent_color: vec4<f32>,
    ghost_color: vec4<f32>,
    background: vec4<f32>,
    dim_rest: f32,
    dim_level: f32,
    highlight_width: f32,
    min_front_radius: f32,
    detail: vec4<f32>,
    ratio: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;

fn clip(x: f32, y: f32) -> vec2<f32> {
    return (vec2<f32>(x, y) - u.center) * u.scale;
}

// Premultiplied: faint ink that deepens where edges pile up.
fn edge_ink() -> vec4<f32> {
    let a = u.edge_alpha * u.edge_color.a * u.dim_rest * (1.0 - u.ratio.y);
    return vec4<f32>(u.edge_color.rgb * a, a);
}

@vertex
fn edge_vs(@location(0) x: f32, @location(1) y: f32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(clip(x, y), 0.0, 1.0);
}

@fragment
fn edge_fs() -> @location(0) vec4<f32> {
    return edge_ink();
}

// The edges while a node is hidden: an edge with a hidden end is not drawn.
struct HidingEdgeOut {
    @builtin(position) position: vec4<f32>,
    @location(0) hidden: f32,
};

@vertex
fn hiding_edge_vs(
    @location(0) x: f32,
    @location(1) y: f32,
    @location(2) flags: vec4<u32>,
) -> HidingEdgeOut {
    var out: HidingEdgeOut;
    out.position = vec4<f32>(clip(x, y), 0.0, 1.0);
    out.hidden = f32((flags.x & HIDDEN) != 0u);
    return out;
}

@fragment
fn hiding_edge_fs(in: HidingEdgeOut) -> @location(0) vec4<f32> {
    // 1 at a hidden end, 0 at a shown one: above 0 all along the edge if
    // either end is hidden.
    if (in.hidden > 0.0) {
        discard;
    }
    return edge_ink();
}

struct NodeOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) radius_px: f32,
    // Halo, a route end's ring, the selection ring (1 selected, 0.5
    // hovered), the pin's ring: each 0 without.
    @location(3) marks: vec4<f32>,
    @location(4) fade: f32,
    // Another client's selection: 1, else 0.
    @location(5) other: f32,
    // How strongly it is drawn: less, as the edges become a field of dots.
    @location(6) shown: f32,
};

fn has(flags: u32, bits: u32) -> f32 {
    return f32((flags & bits) != 0u);
}

// One corner of a node's quad. The nodes in front are drawn in a pass of
// their own (`front_pass`), after the highlighted edges; each pass draws
// nothing for the other's nodes, nor for hidden ones.
fn node(
    corner: u32,
    x: f32,
    y: f32,
    radius: f32,
    color: vec4<f32>,
    flags: u32,
    front_pass: bool,
) -> NodeOut {
    var out: NodeOut;
    let front = (flags & FRONT) != 0u;
    if ((flags & HIDDEN) != 0u || front != front_pass) {
        // Every corner at one point outside the view: no fragments.
        out.position = vec4<f32>(2.0, 2.0, 0.0, 1.0);
        return out;
    }
    // Two triangles over the square [-1, 1]^2, padded by a pixel so the
    // edge of the disc can be smoothed, and by the marks' reach.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[corner];
    var scaled = radius * u.radius_scale;
    if (front) {
        scaled = max(scaled, u.min_front_radius);
    }
    let other = max(scaled + OTHER_GAP, OTHER_LEAST * u.ratio.x) + (OTHER_WIDTH + OTHER_CASING) * u.ratio.x;
    let r = 1.0 + max(scaled + has(flags, MARKED) * MARK_REACH, has(flags, OTHER) * other);
    out.position = vec4<f32>(clip(x, y) + c * r * u.pixel, 0.0, 1.0);
    out.local = c * r;
    out.color = color;
    out.radius_px = scaled;
    out.marks = vec4<f32>(
        has(flags, HIGHLIGHTED),
        has(flags, SEED),
        max(has(flags, SELECTED), 0.5 * has(flags, HOVERED)),
        has(flags, PINNED),
    );
    out.other = has(flags, OTHER);
    out.fade = 1.0;
    out.shown = 1.0;
    if (!front) {
        out.fade = mix(u.dim_rest, u.dim_level, has(flags, DIMMED));
        out.shown = 1.0 - u.ratio.y;
    }
    return out;
}

@vertex
fn node_vs(
    @builtin(vertex_index) corner: u32,
    @location(0) x: f32,
    @location(1) y: f32,
    @location(2) radius: f32,
    @location(3) color: vec4<f32>,
    @location(4) flags: vec4<u32>,
) -> NodeOut {
    return node(corner, x, y, radius, color, flags.x, false);
}

@vertex
fn front_node_vs(
    @builtin(vertex_index) corner: u32,
    @location(0) x: f32,
    @location(1) y: f32,
    @location(2) radius: f32,
    @location(3) color: vec4<f32>,
    @location(4) flags: vec4<u32>,
) -> NodeOut {
    return node(corner, x, y, radius, color, flags.x, true);
}

// How much of a pixel `d` from the centre a ring from `lo` to `hi` covers.
fn ring(d: f32, lo: f32, hi: f32) -> f32 {
    return clamp(min(d - lo, hi - d) + 0.5, 0.0, 1.0);
}

// `color` at `coverage` over `below` (premultiplied).
fn over(below: vec4<f32>, color: vec4<f32>, coverage: f32) -> vec4<f32> {
    let a = color.a * coverage;
    return vec4<f32>(color.rgb * a, a) + below * (1.0 - a);
}

// A dashed ring from `lo` to `hi`, its dashes about `period` pixels apart
// (a whole number of them round it), each a little over half that long.
fn dashed(local: vec2<f32>, lo: f32, hi: f32, period: f32) -> f32 {
    let around = 6.2831853 * max(0.5 * (lo + hi), 1.0);
    let n = max(4.0, round(around / period));
    let turn = atan2(local.y, local.x) / 6.2831853 + 0.5;
    let along = fract(turn * n) * around / n;
    let on = 0.55 * around / n;
    let dash = clamp(min(along, on - along) + 0.5, 0.0, 1.0);
    return ring(length(local), lo, hi) * dash;
}

@fragment
fn node_fs(in: NodeOut) -> @location(0) vec4<f32> {
    let d = length(in.local);
    let r = in.radius_px;
    var c = vec4<f32>(0.0);
    // The halo: a glow fading out past the disc.
    let glow = 0.5 * clamp(1.0 - (d - r) / (MARK_REACH - 2.0), 0.0, 1.0);
    c = over(c, u.highlight_color, in.marks.x * glow);
    // The disc.
    c = over(c, in.color, clamp(r + 0.5 - d, 0.0, 1.0));
    // The pin: a small ring hugging the disc.
    c = over(c, u.pin_color, in.marks.w * ring(d, r + 0.5, r + 2.0));
    // A route's end, or a seed.
    c = over(c, u.highlight_color, in.marks.y * ring(d, r + 3.0, r + 5.0));
    // Selected (2 px) or hovered (1 px), outside a route end's ring.
    let s = r + 3.0 + 3.0 * in.marks.y;
    let width = 1.0 + step(0.75, in.marks.z);
    c = over(c, u.selection_color, step(0.25, in.marks.z) * ring(d, s, s + width));
    // Another client's selection: a dashed ring outside all of those, so
    // a node can carry both, on a band of the background's colour. Never a
    // fill.
    if (in.other > 0.0) {
        let lo = max(r + OTHER_GAP, OTHER_LEAST * u.ratio.x);
        let hi = lo + OTHER_WIDTH * u.ratio.x;
        let casing = OTHER_CASING * u.ratio.x;
        c = over(c, u.background, 0.85 * ring(d, lo - casing, hi + casing));
        c = over(c, u.agent_color, dashed(in.local, lo, hi, 7.0 * u.ratio.x));
    }
    if (c.a <= 0.0) {
        discard;
    }
    // Dimmed, a node fades toward the background but stays opaque: the
    // edges under it do not show through.
    return vec4<f32>(mix(u.background.rgb * c.a, c.rgb, in.fade), c.a) * in.shown;
}

// A highlighted edge: a quad along the segment, round at both ends.
struct WideOut {
    @builtin(position) position: vec4<f32>,
    // Pixels along the segment from its start, and across it.
    @location(0) at: vec2<f32>,
    @location(1) len: f32,
};

@vertex
fn wide_vs(
    @builtin(vertex_index) corner: u32,
    @location(0) a: vec2<f32>,
    @location(1) b: vec2<f32>,
) -> WideOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[corner];
    // In pixels from the centre of the view.
    let pa = clip(a.x, a.y) / u.pixel;
    let pb = clip(b.x, b.y) / u.pixel;
    let d = pb - pa;
    let len = length(d);
    var dir = vec2<f32>(1.0, 0.0);
    if (len > 1e-6) {
        dir = d / len;
    }
    // Half the width, and a pixel to smooth the edge in.
    let reach = 0.5 * u.highlight_width + 1.0;
    let along = c.x * len + (2.0 * c.x - 1.0) * reach;
    let across = c.y * reach;
    var out: WideOut;
    out.position = vec4<f32>(
        (pa + dir * along + vec2<f32>(-dir.y, dir.x) * across) * u.pixel, 0.0, 1.0);
    out.at = vec2<f32>(along, across);
    out.len = len;
    return out;
}

@fragment
fn wide_fs(in: WideOut) -> @location(0) vec4<f32> {
    // The distance to the segment.
    let past = max(max(-in.at.x, in.at.x - in.len), 0.0);
    let dist = length(vec2<f32>(past, in.at.y));
    let coverage = clamp(0.5 * u.highlight_width + 0.5 - dist, 0.0, 1.0);
    if (coverage <= 0.0) {
        discard;
    }
    let a = u.highlight_color.a * coverage;
    return vec4<f32>(u.highlight_color.rgb * a, a);
}

// An edge's mark: a quad as wide as its weight, or its arrowhead. `mark` is
// its size in pixels, its ink (negative: of the highlight colour), its
// destination's radius and how far from that disc an arrowhead stops.
struct MarkOut {
    @builtin(position) position: vec4<f32>,
    // Pixels along the segment from its start (an arrowhead: back from its
    // tip), and across it.
    @location(0) at: vec2<f32>,
    @location(1) len: f32,
    @location(2) size: f32,
    @location(3) ink: vec4<f32>,
};

// Premultiplied.
fn mark_ink(alpha: f32) -> vec4<f32> {
    var c = u.edge_color;
    var a = alpha * u.dim_rest * (1.0 - u.ratio.y);
    if (alpha < 0.0) {
        c = u.highlight_color;
        a = -alpha;
    }
    a = a * c.a;
    return vec4<f32>(c.rgb * a, a);
}

@vertex
fn weight_vs(
    @builtin(vertex_index) corner: u32,
    @location(0) a: vec2<f32>,
    @location(1) b: vec2<f32>,
    @location(2) mark: vec4<f32>,
) -> MarkOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[corner];
    let pa = clip(a.x, a.y) / u.pixel;
    let pb = clip(b.x, b.y) / u.pixel;
    let d = pb - pa;
    let len = length(d);
    var dir = vec2<f32>(1.0, 0.0);
    if (len > 1e-6) {
        dir = d / len;
    }
    let along = c.x * len;
    let across = c.y * (0.5 * mark.x + 1.0);
    var out: MarkOut;
    out.position = vec4<f32>(
        (pa + dir * along + vec2<f32>(-dir.y, dir.x) * across) * u.pixel, 0.0, 1.0);
    out.at = vec2<f32>(along, across);
    out.len = len;
    out.size = mark.x;
    out.ink = mark_ink(mark.y);
    return out;
}

@fragment
fn weight_fs(in: MarkOut) -> @location(0) vec4<f32> {
    // Under a pixel wide, fainter.
    let coverage = clamp(0.5 * in.size + 0.5 - abs(in.at.y), 0.0, min(1.0, in.size));
    if (coverage <= 0.0) {
        discard;
    }
    return in.ink * coverage;
}

// Half an arrowhead's width, as a share of its length.
const ARROW_HALF: f32 = 0.42;

@vertex
fn arrow_vs(
    @builtin(vertex_index) corner: u32,
    @location(0) a: vec2<f32>,
    @location(1) b: vec2<f32>,
    @location(2) mark: vec4<f32>,
) -> MarkOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[corner];
    let pa = clip(a.x, a.y) / u.pixel;
    let pb = clip(b.x, b.y) / u.pixel;
    let d = pb - pa;
    let len = length(d);
    let size = mark.x;
    // Where its tip is along the edge: at the destination's disc.
    let tip = len - mark.z * u.radius_scale - mark.w;
    // On an edge too short to carry it, none; it fades in as the view
    // zooms in.
    let room = smoothstep(1.8 * size, 3.2 * size, tip);
    var out: MarkOut;
    if (!(room > 0.0)) {
        out.position = vec4<f32>(2.0, 2.0, 0.0, 1.0);
        return out;
    }
    let dir = d / len;
    let back = c.x * (size + 2.0) - 1.0;
    let across = c.y * (ARROW_HALF * size + 1.0);
    out.position = vec4<f32>(
        (pa + dir * (tip - back) + vec2<f32>(-dir.y, dir.x) * across) * u.pixel, 0.0, 1.0);
    out.at = vec2<f32>(back, across);
    out.len = len;
    out.size = size;
    out.ink = mark_ink(mark.y) * room;
    return out;
}

@fragment
fn arrow_fs(in: MarkOut) -> @location(0) vec4<f32> {
    // Inside the two sides, which meet at the tip, and before the base.
    let slant = inverseSqrt(1.0 + ARROW_HALF * ARROW_HALF);
    let side = (ARROW_HALF * in.at.x - abs(in.at.y)) * slant;
    let coverage = clamp(min(side, in.size - in.at.x) + 0.5, 0.0, 1.0);
    if (coverage <= 0.0) {
        discard;
    }
    return in.ink * coverage;
}

// A preview's ghosts (`Renderer::set_ghost`): what a delta would do, drawn
// over everything, in the ghost colour, and dashed: "not yet". And the nodes
// the last step added (`Renderer::set_fresh`), solid: what happened.
// (These are CSS pixels.)
const GHOST_MIN_RADIUS: f32 = 7.0;
const FRESH_MIN_RADIUS: f32 = 3.5;
// Where a ghost edge stops short of its ends, in pixels: clear of a node.
const GHOST_EDGE_GAP: f32 = 8.0;

struct GhostOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) radius_px: f32,
    // 1 for a node that would come, 2 for one that would go; 3 for one the
    // user's step added, 4 for one another client's did.
    @location(2) kind: f32,
    @location(3) color: vec4<f32>,
};

@vertex
fn ghost_node_vs(
    @builtin(vertex_index) corner: u32,
    @location(0) x: f32,
    @location(1) y: f32,
    @location(2) radius: f32,
    @location(3) color: vec4<f32>,
    @location(4) flags: vec4<u32>,
) -> GhostOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[corner];
    let ratio = u.ratio.x;
    let fresh = flags.y >= 3u;
    let least = select(GHOST_MIN_RADIUS, FRESH_MIN_RADIUS, fresh) * ratio;
    let scaled = max(radius * u.radius_scale, least);
    let r = select(scaled + 6.0 * ratio, fresh_ring(scaled) + 4.0 * ratio, fresh);
    var out: GhostOut;
    out.position = vec4<f32>(clip(x, y) + c * r * u.pixel, 0.0, 1.0);
    out.local = c * r;
    out.radius_px = scaled;
    out.kind = f32(flags.y);
    out.color = color;
    return out;
}

// Where a new node's ring starts, outside the selection's.
fn fresh_ring(radius: f32) -> f32 {
    return max(radius + 3.0 + 2.5 * u.ratio.x, 6.0 * u.ratio.x);
}

@fragment
fn ghost_node_fs(in: GhostOut) -> @location(0) vec4<f32> {
    let d = length(in.local);
    let r = in.radius_px;
    var c = vec4<f32>(0.0);
    let ratio = u.ratio.x;
    if (in.kind > 2.5) {
        // New: the node, over whatever is there, and a solid ring in the
        // colour of who added it, tinted inside.
        let who = select(u.selection_color, u.agent_color, in.kind > 3.5);
        let lo = fresh_ring(r);
        let hi = lo + 2.0 * ratio;
        c = over(c, u.background, 0.9 * clamp(hi + 1.5 * ratio + 0.5 - d, 0.0, 1.0));
        c = over(c, who, 0.22 * clamp(lo + 0.5 - d, 0.0, 1.0));
        c = over(c, in.color, clamp(r + 0.5 - d, 0.0, 1.0));
        c = over(c, who, ring(d, lo, hi));
    } else if (in.kind > 1.5) {
        // Going: faded toward the background, and struck through, past
        // its rim.
        c = over(c, u.background, 0.6 * clamp(r + 1.5 - d, 0.0, 1.0));
        let across = abs(in.local.x + in.local.y) * 0.70710678;
        let inside = clamp(r + 4.0 * ratio + 0.5 - d, 0.0, 1.0);
        c = over(c, u.ghost_color, clamp(1.25 * ratio + 0.5 - across, 0.0, 1.0) * inside);
    } else {
        // Coming: hollow, the background over what is under it, tinted,
        // with a dashed rim.
        let disc = clamp(r + 0.5 - d, 0.0, 1.0);
        c = over(c, u.background, 0.9 * disc);
        c = over(c, u.ghost_color, 0.15 * disc);
        c = over(c, u.ghost_color, dashed(in.local, r - 1.5 * ratio, r + 1.5 * ratio, 6.0 * ratio));
    }
    if (c.a <= 0.0) {
        discard;
    }
    return c;
}

// A ghost edge: a dashed line, 2 px, along the highlighted edges' quad,
// stopping short of its ends.
@fragment
fn ghost_edge_fs(in: WideOut) -> @location(0) vec4<f32> {
    let along = in.at.x;
    let across = clamp(1.5 - abs(in.at.y), 0.0, 1.0);
    let inside = clamp(min(along, in.len - along) - GHOST_EDGE_GAP + 0.5, 0.0, 1.0);
    let period = 8.0;
    let p = (along / period - floor(along / period)) * period;
    let dash = clamp(min(p, 4.5 - p) + 0.5, 0.0, 1.0);
    let coverage = across * inside * dash;
    if (coverage <= 0.0) {
        discard;
    }
    let a = u.ghost_color.a * coverage;
    return vec4<f32>(u.ghost_color.rgb * a, a);
}

// The detail texture: everything under the highlighted edges, drawn
// before, as a quad where the camera now puts what it shows.
@group(1) @binding(0) var detail_texture: texture_2d<f32>;
@group(1) @binding(1) var detail_sampler: sampler;

struct DetailOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn detail_vs(@builtin(vertex_index) corner: u32) -> DetailOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[corner];
    var out: DetailOut;
    out.position = vec4<f32>(c * u.detail.xy + u.detail.zw, 0.0, 1.0);
    out.uv = vec2<f32>(0.5 + 0.5 * c.x, 0.5 - 0.5 * c.y);
    return out;
}

// Texel for texel: the camera is the one the texture was drawn for.
@fragment
fn detail_copy_fs(in: DetailOut) -> @location(0) vec4<f32> {
    return textureLoad(detail_texture, vec2<i32>(in.position.xy), 0);
}

// Moved and scaled: the camera has changed since.
@fragment
fn detail_fs(in: DetailOut) -> @location(0) vec4<f32> {
    return textureSample(detail_texture, detail_sampler, in.uv);
}
"#;

/// The GPU side of a scene: its pipelines and buffers.
pub struct Renderer {
    edges: wgpu::RenderPipeline,
    /// The edges while a node is hidden: it reads the flags too.
    hiding_edges: wgpu::RenderPipeline,
    nodes: wgpu::RenderPipeline,
    /// The nodes in view, from one buffer ([`Renderer::set_culled_nodes`]).
    culled_nodes: wgpu::RenderPipeline,
    front_nodes: wgpu::RenderPipeline,
    wide_edges: wgpu::RenderPipeline,
    /// The edges by weight, and the arrowheads ([`Renderer::set_marks`]).
    weighted_edges: wgpu::RenderPipeline,
    arrowheads: wgpu::RenderPipeline,
    /// A preview's ghosts ([`Renderer::set_ghost`]).
    ghost_nodes: wgpu::RenderPipeline,
    ghost_edges: wgpu::RenderPipeline,
    /// The detail texture onto a frame: texel for texel, and moved and
    /// scaled.
    detail_copy: wgpu::RenderPipeline,
    detail_scaled: wgpu::RenderPipeline,
    detail_layout: wgpu::BindGroupLayout,
    detail_sampler: wgpu::Sampler,
    /// The detail texture, once a refinement has needed it.
    detail: Option<Detail>,
    /// The field of dots, once asked for ([`Renderer::set_field`]), how
    /// crowded the drawing is, and the ink of the nodes over it.
    field: Option<FieldRenderer>,
    density: f32,
    ink: u32,
    /// The format of the textures drawn into.
    format: wgpu::TextureFormat,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    x: wgpu::Buffer,
    y: wgpu::Buffer,
    radius: wgpu::Buffer,
    color: wgpu::Buffer,
    /// Four bytes a node: its flags, then three unused.
    flags: wgpu::Buffer,
    lines: wgpu::Buffer,
    /// The highlighted edges: each its two ends' positions.
    wide: Instances,
    /// The edges by weight, heaviest first, and the arrowheads, each an
    /// [`EdgeMark`]; whether the first are every edge, so that the lines
    /// are not drawn; and the highlighted edges' arrowheads.
    weighted: Instances,
    arrows: Instances,
    no_lines: bool,
    wide_arrows: Instances,
    /// The highlighted edges by weight, drawn in place of `wide`; none when
    /// the edges have no weights.
    wide_weighted: Instances,
    /// The nodes in front, each a [`FrontNode`].
    front: Instances,
    /// The nodes a frame that does not draw them all draws, most important
    /// first, each a [`FrontNode`] ([`Renderer::set_some_nodes`]).
    some: Instances,
    /// The nodes in view, each a [`FrontNode`], in index order: drawn in
    /// place of every node while `culling`.
    culled: Instances,
    culling: bool,
    /// The nodes drawn over the detail texture, which has no copy of
    /// them ([`Renderer::set_patch_nodes`]), each a [`FrontNode`].
    patch: Instances,
    /// A preview's ghost nodes, each a [`FrontNode`], and its ghost edges,
    /// each `[x, y, x, y]` ([`Renderer::set_ghost`]).
    ghost: Instances,
    ghost_wide: Instances,
    /// The nodes the last step added ([`Renderer::set_fresh`]).
    fresh: Instances,
    n_nodes: u32,
    n_indices: u32,
    /// How many nodes and edges the buffers have room for.
    node_capacity: u32,
    edge_capacity: u32,
    grows: u32,
    /// What the flags ask of a frame ([`Renderer::set_flags`]).
    dims_the_rest: bool,
    any_hidden: bool,
    /// Bytes of flags written to the GPU so far.
    flag_bytes_uploaded: u64,
    /// The background, white unless set.
    pub background: wgpu::Color,
    /// The edges' ink, `0xRRGGBBAA` (grey unless set; see [`crate::scene::Theme`]).
    pub edge_color: u32,
    /// The colours of highlighted edges, halos and a route's ends; of the
    /// selection's rings; and of the pins', each `0xRRGGBBAA`.
    pub highlight_color: u32,
    pub selection_color: u32,
    pub pin_color: u32,
    /// Another client's selection, and a preview's ghosts, `0xRRGGBBAA`.
    pub agent_color: u32,
    pub ghost_color: u32,
    /// Edge opacity, from 0 to 1; lower for dense graphs.
    pub edge_alpha: f32,
    /// How strongly the rest is drawn while a highlight is set, from 0 to 1.
    pub dim_level: f32,
    /// A highlighted edge's width in pixels.
    pub highlight_width: f32,
    /// Canvas pixels in a CSS pixel: how large another client's rings, a
    /// preview's ghosts and the new nodes' rings are drawn. 1 by default.
    pub pixel_ratio: f32,
}

/// How much to shrink every node so that, fitted to a `width` x `height`
/// canvas, the nodes cover at most `coverage` of it: 1 for a small graph,
/// down to `0.15` for a huge one (131K nodes on a laptop screen).
pub fn node_radius_scale(radius: &[f32], width: f32, height: f32, coverage: f32) -> f32 {
    radius_scale_for(disc_area(radius), width, height, coverage)
}

/// The area of every node's disc at full size, in square pixels: what
/// [`node_radius_scale`] reads of the radii, for a caller that keeps it.
pub fn disc_area(radius: &[f32]) -> f32 {
    radius.iter().map(|r| std::f32::consts::PI * r * r).sum()
}

/// [`node_radius_scale`], from the discs' area ([`disc_area`]).
pub fn radius_scale_for(area: f32, width: f32, height: f32, coverage: f32) -> f32 {
    if area <= 0.0 {
        return 1.0;
    }
    (coverage * width * height / area).sqrt().clamp(0.15, 1.0)
}

/// Opacity for `n_edges` edges over `n_nodes` nodes: lighter as edges pile up,
/// so a dense graph reads as density rather than a solid blot.
pub fn default_edge_alpha(n_nodes: usize, n_edges: usize) -> f32 {
    let per_node = n_edges as f32 / n_nodes.max(1) as f32;
    (0.6 / (1.0 + per_node * (n_nodes as f32).log10().max(1.0) / 20.0)).clamp(0.03, 0.6)
}

/// A buffer of `size` bytes that starts with `contents`; the rest is zeros.
fn buffer(
    device: &wgpu::Device,
    label: &str,
    contents: &[u8],
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    debug_assert!(contents.len() as u64 <= size && size > 0);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: !contents.is_empty(),
    });
    if !contents.is_empty() {
        buffer
            .slice(..contents.len() as u64)
            .get_mapped_range_mut()
            .copy_from_slice(contents);
        buffer.unmap();
    }
    buffer
}

/// A node's buffers (`x`, `y`, `radius`, `color`, `flags`) are four bytes a
/// node each; an edge is its two ends' indexes.
const NODE_STRIDE: u64 = 4;
const EDGE_STRIDE: u64 = 8;
/// `COPY_SRC`: a buffer that grows is copied into its successor on the GPU.
const NODE_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::VERTEX
    .union(wgpu::BufferUsages::COPY_DST)
    .union(wgpu::BufferUsages::COPY_SRC);
const EDGE_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::INDEX
    .union(wgpu::BufferUsages::COPY_DST)
    .union(wgpu::BufferUsages::COPY_SRC);

/// The room a view that takes deltas starts with for `len` slots: a
/// sixty-fourth more and a few ([`crate::live::room`]), rounded up to a
/// power of two.
pub fn starting_capacity(len: usize) -> usize {
    (len + crate::live::room(len)).next_power_of_two()
}

/// The capacity to grow to for `needed` slots when there is room for
/// `capacity`: unchanged if they fit, else the next power of two, which is
/// at least double.
pub fn grown_capacity(capacity: u32, needed: u32) -> u32 {
    if needed <= capacity {
        capacity
    } else {
        needed.checked_next_power_of_two().unwrap_or(u32::MAX)
    }
}

/// A highlighted edge on the GPU: `x, y` of each end.
const WIDE_STRIDE: u64 = 16;
const MARK_STRIDE: u64 = std::mem::size_of::<EdgeMark>() as u64;
const FRONT_STRIDE: u64 = std::mem::size_of::<FrontNode>() as u64;

/// A node in front, as its own pass reads it: what the node pipeline reads
/// from five buffers, in one.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct FrontNode {
    pub x: f32,
    pub y: f32,
    /// In pixels, before the view's shrinking.
    pub radius: f32,
    /// R, G, B, A.
    pub color: [u8; 4],
    /// The flags byte, then three unused.
    pub flags: [u8; 4],
}

/// A ghost node's second flags byte ([`Renderer::set_ghost`]): one a
/// delta would add (or show again), drawn hollow with a dashed rim.
pub const GHOST_COMING: u8 = 1;
/// One it would remove: faded, and struck through.
pub const GHOST_GOING: u8 = 2;
/// A node the last step added ([`Renderer::set_fresh`]): the user's step, or
/// another client's.
pub const FRESH_YOURS: u8 = 3;
pub const FRESH_THEIRS: u8 = 4;

impl FrontNode {
    /// A preview's ghost node ([`Renderer::set_ghost`]): its kind in the
    /// second flags byte, no flag of the node's in the first.
    pub fn ghost(x: f32, y: f32, radius: f32, going: bool) -> Self {
        let kind = if going { GHOST_GOING } else { GHOST_COMING };
        Self {
            x,
            y,
            radius,
            color: [0; 4],
            flags: [0, kind, 0, 0],
        }
    }

    /// A node the last step added ([`Renderer::set_fresh`]), by another
    /// client (`theirs`) or by the user.
    pub fn fresh(x: f32, y: f32, radius: f32, color: u32, theirs: bool) -> Self {
        let kind = if theirs { FRESH_THEIRS } else { FRESH_YOURS };
        Self {
            flags: [0, kind, 0, 0],
            ..Self::new(x, y, radius, color, 0)
        }
    }

    pub fn new(x: f32, y: f32, radius: f32, color: u32, flags: u8) -> Self {
        Self {
            x,
            y,
            radius,
            color: color.to_be_bytes(),
            flags: [flags, 0, 0, 0],
        }
    }
}

/// A small instance buffer that is rewritten whole: the highlighted edges,
/// or the nodes in front. It grows by doubling.
struct Instances {
    label: &'static str,
    buffer: wgpu::Buffer,
    stride: u64,
    capacity: u32,
    len: u32,
    bytes_uploaded: u64,
}

impl Instances {
    fn new(device: &wgpu::Device, label: &'static str, stride: u64) -> Self {
        let capacity = 16;
        Self {
            label,
            buffer: Self::buffer(device, label, stride, capacity),
            stride,
            capacity,
            len: 0,
            bytes_uploaded: 0,
        }
    }

    fn buffer(device: &wgpu::Device, label: &str, stride: u64, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(capacity) * stride,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Hold exactly these instances.
    fn set<T: Pod>(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, instances: &[T]) {
        debug_assert_eq!(std::mem::size_of::<T>() as u64, self.stride);
        let n = instances.len() as u32;
        if n > self.capacity {
            self.capacity = n.next_power_of_two();
            self.buffer = Self::buffer(device, self.label, self.stride, self.capacity);
        }
        self.len = n;
        if n > 0 {
            let bytes: &[u8] = bytemuck::cast_slice(instances);
            queue.write_buffer(&self.buffer, 0, bytes);
            self.bytes_uploaded += bytes.len() as u64;
        }
    }

    /// The part of the buffer that holds instances.
    fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(..u64::from(self.len) * self.stride)
    }
}

/// The detail texture: the size of the canvas, in the format of the
/// frames, drawn into a slice at a time and read by the frames.
struct Detail {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
}

impl Drop for Detail {
    fn drop(&mut self) {
        // Now, not when the last reference to it goes.
        self.texture.destroy();
    }
}

/// A run of the draw that fills the detail texture
/// ([`Renderer::draw_slice`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slice {
    /// These edges of the buffer.
    Edges(Range<usize>),
    /// These instances of the pass over every node: of every node, or of
    /// the nodes in view while those are drawn alone
    /// ([`Renderer::nodes_drawn`] of them either way).
    Nodes(Range<usize>),
    /// Nothing: the background alone, with `clear`.
    Nothing,
}

/// What a frame draws under its highlighted edges ([`Renderer::draw_over`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Under {
    /// The first `edges` edges of the buffer, and every node, or the first
    /// `some_nodes` of [`Renderer::set_some_nodes`]: what
    /// [`Renderer::draw_prefix`] draws.
    Live {
        edges: usize,
        some_nodes: Option<usize>,
    },
    /// The detail texture, drawn for the frame's own camera and holding
    /// everything: texel for texel, and then the nodes it has no copy of
    /// ([`Renderer::set_patch_nodes`]).
    Detail,
    /// The detail texture as drawn for the camera `from`, moved and scaled
    /// to where this frame's camera puts it, and over it what `Live` draws.
    Both {
        from: Camera,
        edges: usize,
        some_nodes: Option<usize>,
    },
}

/// What a highlighted edge's width is of its usual one with `edges` of them:
/// a hub's hundreds, all full wide, would paint over what they lie on.
fn crowded(edges: u32) -> f32 {
    const FULL: f32 = 48.0;
    (FULL / (edges as f32).max(FULL)).sqrt().max(1.0 / 3.0)
}

impl Renderer {
    /// Pipelines for drawing into textures of `format`, and buffers for a
    /// graph of these nodes and `n_edges` edges, with room for `room` nodes
    /// and edges if that is more (a view that takes deltas starts with
    /// some, so that its first delta does not grow the buffers).
    ///
    /// The nodes are uploaded; the edges are not: the caller writes them
    /// with [`Renderer::write_edges`], a run at a time, so a million edges
    /// are never held a second time as one list of indexes. Until then the
    /// edge buffer is zeros, which draw nothing.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        x: &[f32],
        y: &[f32],
        style: &NodeStyle,
        n_edges: usize,
        room: (usize, usize),
    ) -> Self {
        let mut pace = Pace::never();
        ready(Self::new_paced(
            device, format, x, y, style, n_edges, room, &mut pace,
        ))
    }

    /// [`Renderer::new`], giving the event loop a turn as `pace` says
    /// between compiling the shader and linking each pipeline, which is
    /// most of what a renderer costs to make.
    #[allow(clippy::too_many_arguments)]
    pub async fn new_paced(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        x: &[f32],
        y: &[f32],
        style: &NodeStyle,
        n_edges: usize,
        room: (usize, usize),
        pace: &mut Pace,
    ) -> Self {
        let n_nodes = x.len();
        pace.breathe().await;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ursa-viz"),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(shader_source())),
        });
        pace.breathe().await;
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uniforms"),
            layout: &bind_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ursa-viz"),
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });
        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let target = [Some(wgpu::ColorTargetState {
            format,
            blend,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let pipeline = |label: &str,
                        vs: &str,
                        fs: &str,
                        topology: wgpu::PrimitiveTopology,
                        buffers: &[wgpu::VertexBufferLayout]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &target,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // One attribute per buffer, four bytes a vertex (or an instance).
        let attribute = |format, shader_location| {
            [wgpu::VertexAttribute {
                format,
                offset: 0,
                shader_location,
            }]
        };
        let float = wgpu::VertexFormat::Float32;
        let floats = [
            attribute(float, 0),
            attribute(float, 1),
            attribute(float, 2),
        ];
        let color_attr = attribute(wgpu::VertexFormat::Unorm8x4, 3);
        // The flags, where each pipeline reads them.
        let edge_flags = attribute(wgpu::VertexFormat::Uint8x4, 2);
        let node_flags = attribute(wgpu::VertexFormat::Uint8x4, 4);
        let per = |attributes, step_mode| wgpu::VertexBufferLayout {
            array_stride: 4,
            step_mode,
            attributes,
        };
        let (vertex, instance) = (wgpu::VertexStepMode::Vertex, wgpu::VertexStepMode::Instance);
        let lines = wgpu::PrimitiveTopology::LineList;
        let triangles = wgpu::PrimitiveTopology::TriangleList;
        let edge_buffers = [per(&floats[0], vertex), per(&floats[1], vertex)];
        let edges = pipeline("edges", "edge_vs", "edge_fs", lines, &edge_buffers);
        pace.breathe().await;
        let hiding_edge_buffers = [
            per(&floats[0], vertex),
            per(&floats[1], vertex),
            per(&edge_flags, vertex),
        ];
        let hiding_edges = pipeline(
            "edges, some hidden",
            "hiding_edge_vs",
            "hiding_edge_fs",
            lines,
            &hiding_edge_buffers,
        );
        pace.breathe().await;
        let node_buffers = [
            per(&floats[0], instance),
            per(&floats[1], instance),
            per(&floats[2], instance),
            per(&color_attr, instance),
            per(&node_flags, instance),
        ];
        let nodes = pipeline("nodes", "node_vs", "node_fs", triangles, &node_buffers);
        pace.breathe().await;
        // The same attributes, from one buffer of `FrontNode`s.
        let front_attr = |format, offset, shader_location| wgpu::VertexAttribute {
            format,
            offset,
            shader_location,
        };
        let front_attrs = [
            front_attr(float, 0, 0),
            front_attr(float, 4, 1),
            front_attr(float, 8, 2),
            front_attr(wgpu::VertexFormat::Unorm8x4, 12, 3),
            front_attr(wgpu::VertexFormat::Uint8x4, 16, 4),
        ];
        let front_buffers = [wgpu::VertexBufferLayout {
            array_stride: FRONT_STRIDE,
            step_mode: instance,
            attributes: &front_attrs,
        }];
        let front_nodes = pipeline(
            "nodes in front",
            "front_node_vs",
            "node_fs",
            triangles,
            &front_buffers,
        );
        pace.breathe().await;
        // The pass over every node, reading one buffer: for the nodes in
        // view alone.
        let culled_nodes = pipeline(
            "nodes in view",
            "node_vs",
            "node_fs",
            triangles,
            &front_buffers,
        );
        pace.breathe().await;
        let wide_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 1,
            },
        ];
        let wide_buffers = [wgpu::VertexBufferLayout {
            array_stride: WIDE_STRIDE,
            step_mode: instance,
            attributes: &wide_attrs,
        }];
        let wide_edges = pipeline(
            "highlighted edges",
            "wide_vs",
            "wide_fs",
            triangles,
            &wide_buffers,
        );
        pace.breathe().await;
        let mark_attrs = [
            wide_attrs[0],
            wide_attrs[1],
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 2,
            },
        ];
        let mark_buffers = [wgpu::VertexBufferLayout {
            array_stride: MARK_STRIDE,
            step_mode: instance,
            attributes: &mark_attrs,
        }];
        let weighted_edges = pipeline(
            "edges by weight",
            "weight_vs",
            "weight_fs",
            triangles,
            &mark_buffers,
        );
        pace.breathe().await;
        let arrowheads = pipeline(
            "arrowheads",
            "arrow_vs",
            "arrow_fs",
            triangles,
            &mark_buffers,
        );
        pace.breathe().await;
        let ghost_edges = pipeline(
            "ghost edges",
            "wide_vs",
            "ghost_edge_fs",
            triangles,
            &wide_buffers,
        );
        pace.breathe().await;
        let ghost_nodes = pipeline(
            "ghost nodes",
            "ghost_node_vs",
            "ghost_node_fs",
            triangles,
            &front_buffers,
        );
        pace.breathe().await;
        // The detail texture onto a frame: no vertex buffer, and no
        // blending (it replaces the background it was cleared with).
        let detail_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("detail"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let over_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ursa-viz, over the detail"),
            bind_group_layouts: &[Some(&bind_layout), Some(&detail_layout)],
            immediate_size: 0,
        });
        let replace = [Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let detail_pipeline = |label: &str, fs: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&over_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("detail_vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &replace,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let detail_copy = detail_pipeline("detail", "detail_copy_fs");
        pace.breathe().await;
        let detail_scaled = detail_pipeline("detail, moved", "detail_fs");
        pace.breathe().await;
        let detail_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("detail"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let theme = Theme::light();
        // An empty graph's buffers hold room for one node and one edge: a
        // zero-sized buffer cannot be bound.
        let node_capacity = n_nodes.max(room.0).max(1);
        let edge_capacity = n_edges.max(room.1);
        let node = |label: &str, contents: &[u8]| {
            buffer(
                device,
                label,
                contents,
                node_capacity as u64 * NODE_STRIDE,
                NODE_USAGE,
            )
        };
        let lines = buffer(
            device,
            "edges",
            &[],
            edge_capacity.max(1) as u64 * EDGE_STRIDE,
            EDGE_USAGE,
        );
        Self {
            edges,
            hiding_edges,
            nodes,
            culled_nodes,
            front_nodes,
            wide_edges,
            weighted_edges,
            arrowheads,
            ghost_nodes,
            ghost_edges,
            detail_copy,
            detail_scaled,
            detail_layout,
            detail_sampler,
            detail: None,
            field: None,
            density: 0.0,
            ink: theme.ink,
            format,
            uniforms,
            bind_group,
            x: node("x", bytemuck::cast_slice(x)),
            y: node("y", bytemuck::cast_slice(y)),
            radius: node("radius", bytemuck::cast_slice(&style.radius)),
            color: node("color", &rgba_bytes(&style.color)),
            flags: node("flags", &[]),
            edge_capacity: edge_capacity as u32,
            lines,
            wide: Instances::new(device, "highlighted edges", WIDE_STRIDE),
            weighted: Instances::new(device, "edges by weight", MARK_STRIDE),
            arrows: Instances::new(device, "arrowheads", MARK_STRIDE),
            no_lines: false,
            wide_arrows: Instances::new(device, "highlighted arrowheads", MARK_STRIDE),
            wide_weighted: Instances::new(device, "highlighted edges by weight", MARK_STRIDE),
            front: Instances::new(device, "nodes in front", FRONT_STRIDE),
            some: Instances::new(device, "some nodes", FRONT_STRIDE),
            culled: Instances::new(device, "nodes in view", FRONT_STRIDE),
            culling: false,
            patch: Instances::new(device, "nodes over the detail", FRONT_STRIDE),
            ghost: Instances::new(device, "ghost nodes", FRONT_STRIDE),
            ghost_wide: Instances::new(device, "ghost edges", WIDE_STRIDE),
            fresh: Instances::new(device, "new nodes", FRONT_STRIDE),
            n_nodes: n_nodes as u32,
            n_indices: 2 * n_edges as u32,
            node_capacity: node_capacity as u32,
            grows: 0,
            dims_the_rest: false,
            any_hidden: false,
            flag_bytes_uploaded: 0,
            background: wgpu::Color::WHITE,
            edge_color: theme.edge,
            highlight_color: theme.highlight,
            selection_color: theme.selection,
            pin_color: theme.pin,
            agent_color: theme.agent,
            ghost_color: theme.ghost,
            edge_alpha: default_edge_alpha(n_nodes, n_edges),
            dim_level: DIM_LEVEL,
            highlight_width: HIGHLIGHT_WIDTH,
            pixel_ratio: 1.0,
        }
    }

    /// Upload new positions (one per node, as when the renderer was made).
    pub fn set_positions(&self, queue: &wgpu::Queue, x: &[f32], y: &[f32]) {
        if self.n_nodes == 0 {
            return;
        }
        queue.write_buffer(&self.x, 0, bytemuck::cast_slice(x));
        queue.write_buffer(&self.y, 0, bytemuck::cast_slice(y));
    }

    /// Draw with `theme`'s background, edge ink and highlight colours (node
    /// colours are the style's: see [`crate::view::View::set_theme`]).
    pub fn set_theme(&mut self, theme: &Theme) {
        let [r, g, b, a] = rgba(theme.background);
        self.background = wgpu::Color {
            r: r.into(),
            g: g.into(),
            b: b.into(),
            a: a.into(),
        };
        self.edge_color = theme.edge;
        self.highlight_color = theme.highlight;
        self.selection_color = theme.selection;
        self.pin_color = theme.pin;
        self.agent_color = theme.agent;
        self.ghost_color = theme.ghost;
        self.ink = theme.ink;
    }

    /// Draw the edges as a field of dots where they crowd
    /// ([`crate::field`]), or never. The device must be able to
    /// ([`FieldRenderer::supported`]).
    pub fn set_field(&mut self, device: &wgpu::Device, on: bool) {
        match on {
            true if self.field.is_none() => {
                self.field = Some(FieldRenderer::new(device, self.format));
            }
            true => {}
            false => self.field = None,
        }
    }

    /// The field of dots, if it is on.
    pub fn field(&self) -> Option<&FieldRenderer> {
        self.field.as_ref()
    }

    /// [`Renderer::field`], to change.
    pub fn field_mut(&mut self) -> Option<&mut FieldRenderer> {
        self.field.as_mut()
    }

    /// How crowded the drawing is ([`crate::field::density`]).
    pub fn set_density(&mut self, density: f32) {
        self.density = density;
    }

    /// How the edges are drawn as `camera` sees them: lines alone, without
    /// a field.
    pub fn tone(&self, camera: &Camera) -> Tone {
        let density = match self.field {
            Some(_) => self.density,
            None => 0.0,
        };
        let cell = Lattice::of(camera, self.pixel_ratio).cell;
        crate::field::tone(density, cell)
    }

    fn look(&self, camera: &Camera) -> Look {
        let b = self.background;
        Look {
            camera: *camera,
            tone: self.tone(camera),
            rest: if self.dims_the_rest {
                self.dim_level
            } else {
                1.0
            },
            ratio: self.pixel_ratio,
            ink: self.ink,
            paper: [b.r as f32, b.g as f32, b.b as f32, b.a as f32],
        }
    }

    fn field_edges(&self) -> Edges<'_> {
        Edges {
            x: &self.x,
            y: &self.y,
            color: &self.color,
            flags: self.any_hidden.then_some(&self.flags),
            lines: &self.lines,
        }
    }

    /// Upload new radii and colours.
    pub fn set_style(&self, queue: &wgpu::Queue, style: &NodeStyle) {
        if self.n_nodes == 0 {
            return;
        }
        queue.write_buffer(&self.radius, 0, bytemuck::cast_slice(&style.radius));
        queue.write_buffer(&self.color, 0, &rgba_bytes(&style.color));
    }

    /// Draw `n_nodes` nodes and `n_edges` edges: the first of those the
    /// buffers hold, so fewer is a shorter range and nothing else. More
    /// needs their slots written ([`Renderer::write_nodes`],
    /// [`Renderer::write_edges`], [`Renderer::set_flags`]); the buffers grow
    /// to hold them, by doubling, and what they held is copied on the GPU,
    /// not uploaded again.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        n_nodes: usize,
        n_edges: usize,
    ) {
        self.reserve(device, queue, n_nodes, n_edges);
        self.n_nodes = n_nodes as u32;
        self.n_indices = 2 * n_edges as u32;
    }

    /// Make room for `n_nodes` nodes and `n_edges` edges, if there is not:
    /// the buffers grow to the next power of two that holds them, and what
    /// they held is copied on the GPU. A view that will take deltas reserves
    /// some room when it is made, so that its first delta does not pay for
    /// the copy.
    pub fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        n_nodes: usize,
        n_edges: usize,
    ) {
        let (n_nodes, n_edges) = (n_nodes as u32, n_edges as u32);
        let node_capacity = grown_capacity(self.node_capacity, n_nodes);
        let edge_capacity = grown_capacity(self.edge_capacity, n_edges);
        if node_capacity > self.node_capacity || edge_capacity > self.edge_capacity {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("grow"),
            });
            let mut grow = |old: &mut wgpu::Buffer, label, usage, size: u64, keep: u64| {
                let new = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage,
                    mapped_at_creation: false,
                });
                if keep > 0 {
                    encoder.copy_buffer_to_buffer(old, 0, &new, 0, keep);
                }
                *old = new;
            };
            if node_capacity > self.node_capacity {
                let size = u64::from(node_capacity) * NODE_STRIDE;
                let keep = u64::from(self.n_nodes) * NODE_STRIDE;
                grow(&mut self.x, "x", NODE_USAGE, size, keep);
                grow(&mut self.y, "y", NODE_USAGE, size, keep);
                grow(&mut self.radius, "radius", NODE_USAGE, size, keep);
                grow(&mut self.color, "color", NODE_USAGE, size, keep);
                grow(&mut self.flags, "flags", NODE_USAGE, size, keep);
                self.node_capacity = node_capacity;
            }
            if edge_capacity > self.edge_capacity {
                let size = u64::from(edge_capacity) * EDGE_STRIDE;
                let keep = u64::from(self.n_indices / 2) * EDGE_STRIDE;
                grow(&mut self.lines, "edges", EDGE_USAGE, size, keep);
                self.edge_capacity = edge_capacity;
            }
            queue.submit([encoder.finish()]);
            self.grows += 1;
        }
    }

    /// Write the flags of the nodes from `first` on, four bytes a node,
    /// when they are all that changed and what the flags ask of a frame did
    /// not ([`Renderer::set_flags`] otherwise). Returns the bytes written.
    pub fn write_flags(&mut self, queue: &wgpu::Queue, first: usize, flags: &[u8]) -> u64 {
        debug_assert!(first + flags.len() <= self.node_capacity as usize);
        if flags.is_empty() {
            return 0;
        }
        let bytes = flag_bytes(flags);
        queue.write_buffer(&self.flags, first as u64 * NODE_STRIDE, &bytes);
        self.flag_bytes_uploaded += bytes.len() as u64;
        bytes.len() as u64
    }

    /// Write the nodes from `first` on: their positions, radii and colours
    /// (`0xRRGGBBAA`), 16 bytes a node. Their flags are
    /// [`Renderer::set_flags`]'s. Returns the bytes written.
    pub fn write_nodes(
        &self,
        queue: &wgpu::Queue,
        first: usize,
        x: &[f32],
        y: &[f32],
        radius: &[f32],
        color: &[u32],
    ) -> u64 {
        debug_assert!(first + x.len() <= self.node_capacity as usize);
        if x.is_empty() {
            return 0;
        }
        let at = first as u64 * NODE_STRIDE;
        queue.write_buffer(&self.x, at, bytemuck::cast_slice(x));
        queue.write_buffer(&self.y, at, bytemuck::cast_slice(y));
        queue.write_buffer(&self.radius, at, bytemuck::cast_slice(radius));
        queue.write_buffer(&self.color, at, &rgba_bytes(color));
        4 * NODE_STRIDE * x.len() as u64
    }

    /// Write the radii of the nodes from `first` on, and their colours if
    /// given: four bytes a node each. Returns the bytes written.
    pub fn write_styles(
        &self,
        queue: &wgpu::Queue,
        first: usize,
        radius: &[f32],
        color: Option<&[u32]>,
    ) -> u64 {
        debug_assert!(first + radius.len() <= self.node_capacity as usize);
        if radius.is_empty() {
            return 0;
        }
        let at = first as u64 * NODE_STRIDE;
        let mut bytes = NODE_STRIDE * radius.len() as u64;
        queue.write_buffer(&self.radius, at, bytemuck::cast_slice(radius));
        if let Some(color) = color {
            queue.write_buffer(&self.color, at, &rgba_bytes(color));
            bytes += NODE_STRIDE * color.len() as u64;
        }
        bytes
    }

    /// Write the edges from `first` on: `src, dst` each, eight bytes an
    /// edge. An edge that is not to be drawn is `src, src`. Returns the
    /// bytes written.
    pub fn write_edges(&self, queue: &wgpu::Queue, first: usize, line_indices: &[u32]) -> u64 {
        debug_assert!(first + line_indices.len() / 2 <= self.edge_capacity as usize);
        if line_indices.is_empty() {
            return 0;
        }
        let bytes: &[u8] = bytemuck::cast_slice(line_indices);
        queue.write_buffer(&self.lines, first as u64 * EDGE_STRIDE, bytes);
        bytes.len() as u64
    }

    /// A new edge buffer with the room this one has, to fill
    /// ([`Renderer::write_edges_to`]) and then draw from
    /// ([`Renderer::replace_edges`]): the edges in another order, written
    /// across several frames while the frames draw the old one.
    pub fn edge_buffer(&self, device: &wgpu::Device) -> wgpu::Buffer {
        buffer(
            device,
            "edges",
            &[],
            u64::from(self.edge_capacity.max(1)) * EDGE_STRIDE,
            EDGE_USAGE,
        )
    }

    /// [`Renderer::write_edges`], into a buffer from
    /// [`Renderer::edge_buffer`].
    pub fn write_edges_to(
        &self,
        queue: &wgpu::Queue,
        edges: &wgpu::Buffer,
        first: usize,
        line_indices: &[u32],
    ) -> u64 {
        debug_assert!(first + line_indices.len() / 2 <= self.edge_capacity as usize);
        if line_indices.is_empty() {
            return 0;
        }
        let bytes: &[u8] = bytemuck::cast_slice(line_indices);
        queue.write_buffer(edges, first as u64 * EDGE_STRIDE, bytes);
        bytes.len() as u64
    }

    /// Draw the edges from `edges`, a buffer from [`Renderer::edge_buffer`]
    /// made since the buffers last grew, with every slot drawn written.
    pub fn replace_edges(&mut self, edges: wgpu::Buffer) {
        debug_assert_eq!(
            edges.size(),
            u64::from(self.edge_capacity.max(1)) * EDGE_STRIDE
        );
        self.lines = edges;
    }

    /// How many nodes and edges are drawn.
    pub fn counts(&self) -> (usize, usize) {
        (self.n_nodes as usize, self.n_indices as usize / 2)
    }

    /// How many nodes and edges the buffers have room for.
    pub fn capacity(&self) -> (usize, usize) {
        (self.node_capacity as usize, self.edge_capacity as usize)
    }

    /// How many times the buffers have grown.
    pub fn grows(&self) -> u32 {
        self.grows
    }

    /// Upload the flags of the nodes in `dirty` (see
    /// [`HighlightState::take_dirty`]), four bytes a node, and note what
    /// `highlight` asks of a frame: whether the rest is dimmed, and whether
    /// any node is hidden. Nothing else is uploaded.
    ///
    /// [`HighlightState::take_dirty`]: crate::highlight::HighlightState::take_dirty
    pub fn set_flags(
        &mut self,
        queue: &wgpu::Queue,
        highlight: &crate::highlight::HighlightState,
        dirty: &[Range<usize>],
    ) {
        let flags = highlight.flags();
        for run in dirty {
            let bytes = flag_bytes(&flags[run.clone()]);
            queue.write_buffer(&self.flags, 4 * run.start as u64, &bytes);
            self.flag_bytes_uploaded += bytes.len() as u64;
        }
        self.dims_the_rest = highlight.dims_the_rest();
        self.any_hidden = highlight.any_hidden();
    }

    /// Draw these highlighted edges: each `[x, y, x, y]`, its two ends, 16
    /// bytes. Call it again when the positions change. The buffer grows by
    /// doubling; the graph's own edges are never touched.
    pub fn set_highlight_edges(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        ends: &[[f32; 4]],
    ) {
        self.wide.set(device, queue, ends);
    }

    /// Draw these edges by weight, heaviest first, over the lines and under
    /// the nodes; with `every`, they are every edge, and the lines are not
    /// drawn. 32 bytes each; call it again when the positions change.
    pub fn set_weighted_edges(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        edges: &[EdgeMark],
        every: bool,
    ) {
        self.weighted.set(device, queue, edges);
        self.no_lines = every;
    }

    /// Draw these arrowheads over the edges and under the nodes, 32 bytes
    /// each; call it again when the positions or the radii change.
    pub fn set_arrows(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, arrows: &[EdgeMark]) {
        self.arrows.set(device, queue, arrows);
    }

    /// Draw these arrowheads on the highlighted edges, and with any
    /// `edges`, those by weight in place of
    /// [`Renderer::set_highlight_edges`]'s one width.
    pub fn set_highlight_marks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        edges: &[EdgeMark],
        arrows: &[EdgeMark],
    ) {
        self.wide_weighted.set(device, queue, edges);
        self.wide_arrows.set(device, queue, arrows);
    }

    /// How many edges are drawn by weight, how many arrowheads there are,
    /// and how many on the highlighted edges.
    pub fn marks(&self) -> (u32, u32, u32) {
        (self.weighted.len, self.arrows.len, self.wide_arrows.len)
    }

    /// The first `most` of the edges by weight, and of the arrowheads, into
    /// `pass`.
    fn pass_marks(&self, pass: &mut wgpu::RenderPass<'_>, most: u32) {
        for (pipeline, marks) in [
            (&self.weighted_edges, &self.weighted),
            (&self.arrowheads, &self.arrows),
        ] {
            let count = marks.len.min(most);
            if count > 0 {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, marks.slice());
                pass.draw(0..6, 0..count);
            }
        }
    }

    /// Draw these nodes in front, over the highlighted edges: the nodes
    /// flagged [`crate::highlight::flag::FRONT`], 20 bytes each. Call it
    /// again when their positions, styles or flags change. The pass over
    /// every node leaves them out by their flags.
    pub fn set_front_nodes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        nodes: &[FrontNode],
    ) {
        self.front.set(device, queue, nodes);
    }

    /// Draw a preview's ghosts over everything (the graph's own buffers are
    /// never touched): `nodes`, each a [`FrontNode::ghost`], hollow with a
    /// dashed rim, or struck through if it would go; and `edges`, each
    /// `[x, y, x, y]`, dashed. Empty arrays draw none. Call it again when
    /// the positions change.
    pub fn set_ghost(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        nodes: &[FrontNode],
        edges: &[[f32; 4]],
    ) {
        self.ghost.set(device, queue, nodes);
        self.ghost_wide.set(device, queue, edges);
    }

    /// Mark the nodes the last step added, over the graph: each a
    /// [`FrontNode::fresh`]. An empty slice marks none.
    pub fn set_fresh(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, nodes: &[FrontNode]) {
        self.fresh.set(device, queue, nodes);
    }

    /// How many ghost nodes and edges are drawn.
    pub fn ghosts(&self) -> (u32, u32) {
        (self.ghost.len, self.ghost_wide.len)
    }

    /// The nodes for a frame that does not draw them all
    /// ([`Renderer::draw_prefix`]), most important first: such a frame draws
    /// the first of these. 20 bytes each; call it again when their
    /// positions, styles or flags change. A node in front is left out of
    /// the pass by its flags, as it is of the pass over every node.
    pub fn set_some_nodes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        nodes: &[FrontNode],
    ) {
        self.some.set(device, queue, nodes);
    }

    /// How many nodes [`Renderer::set_some_nodes`] holds.
    pub fn some_nodes(&self) -> u32 {
        self.some.len
    }

    /// Draw only these nodes in the pass over every node (`Some`: the nodes
    /// in view, in index order, 20 bytes each), or every node again
    /// (`None`, which uploads nothing). The nodes given must be every node
    /// that pass would put a fragment on the canvas for, as they are in the
    /// node buffers: the frame is then the same, bit for bit. Whoever
    /// changes a position, a style, a flag or the camera says so again.
    pub fn set_culled_nodes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        nodes: Option<&[FrontNode]>,
    ) {
        self.culling = nodes.is_some();
        if let Some(nodes) = nodes {
            self.culled.set(device, queue, nodes);
        }
    }

    /// Draw every node again in the pass over every node.
    pub fn set_culled_nodes_off(&mut self) {
        self.culling = false;
    }

    /// How many instances the pass over every node draws: every node, or
    /// the nodes in view ([`Renderer::set_culled_nodes`]).
    pub fn nodes_drawn(&self) -> u32 {
        if self.culling {
            self.culled.len
        } else {
            self.n_nodes
        }
    }

    /// Bytes of nodes in view written to the GPU so far.
    pub fn culled_bytes_uploaded(&self) -> u64 {
        self.culled.bytes_uploaded
    }

    /// How many highlighted edges are drawn.
    pub fn highlight_edges(&self) -> u32 {
        self.wide.len
    }

    /// How many nodes are drawn in front.
    pub fn front_nodes(&self) -> u32 {
        self.front.len
    }

    /// Bytes of flags written to the GPU so far.
    pub fn flag_bytes_uploaded(&self) -> u64 {
        self.flag_bytes_uploaded
    }

    /// Bytes of highlighted edges written to the GPU so far.
    pub fn highlight_bytes_uploaded(&self) -> u64 {
        self.wide.bytes_uploaded
    }

    /// Bytes of nodes in front written to the GPU so far.
    pub fn front_bytes_uploaded(&self) -> u64 {
        self.front.bytes_uploaded
    }

    /// Draw the scene into `target` as `camera` sees it.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        camera: &Camera,
        draw_nodes: bool,
        radius_scale: f32,
    ) {
        let all = self.n_indices as usize / 2;
        self.draw_prefix(
            device,
            queue,
            target,
            camera,
            draw_nodes,
            radius_scale,
            all,
            None,
        );
    }

    /// [`Renderer::draw`], with only the first `edges` edges of the buffer
    /// (all of them, if there are fewer), drawn as much deeper as makes up
    /// for the rest ([`prefix_alpha`]); and, if `some_nodes` is given, with
    /// only the first that many of the nodes of
    /// [`Renderer::set_some_nodes`] in place of every node. The highlighted
    /// edges and the nodes in front are drawn as ever.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_prefix(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        camera: &Camera,
        draw_nodes: bool,
        radius_scale: f32,
        edges: usize,
        some_nodes: Option<usize>,
    ) {
        let under = Under::Live { edges, some_nodes };
        self.draw_over(
            device,
            queue,
            target,
            camera,
            draw_nodes,
            radius_scale,
            under,
        );
    }

    /// What the shaders read to draw as `camera` sees, with `edges` of the
    /// edges drawn and the detail texture at `detail`.
    fn uniforms_for(
        &self,
        camera: &Camera,
        radius_scale: f32,
        edges: usize,
        detail: [f32; 4],
    ) -> Uniforms {
        let all = self.n_indices as usize / 2;
        let (w, h) = camera.viewport;
        let s = camera.pixels_per_unit;
        Uniforms {
            center: [camera.center.0, camera.center.1],
            scale: [2.0 * s / w, 2.0 * s / h],
            pixel: [2.0 / w, 2.0 / h],
            edge_alpha: prefix_alpha(self.edge_alpha, edges, all),
            radius_scale,
            edge_color: rgba(self.edge_color),
            highlight_color: rgba(self.highlight_color),
            selection_color: rgba(self.selection_color),
            pin_color: rgba(self.pin_color),
            agent_color: rgba(self.agent_color),
            ghost_color: rgba(self.ghost_color),
            background: [
                self.background.r as f32,
                self.background.g as f32,
                self.background.b as f32,
                self.background.a as f32,
            ],
            dim_rest: if self.dims_the_rest {
                self.dim_level
            } else {
                1.0
            },
            dim_level: self.dim_level,
            highlight_width: self.highlight_width * crowded(self.highlight_edges()),
            min_front_radius: MIN_FRONT_RADIUS,
            detail,
            ratio: [self.pixel_ratio, self.tone(camera).dots, 0.0, 0.0],
        }
    }

    /// The first `edges` edges of the buffer, into `pass`.
    fn pass_edges(&self, pass: &mut wgpu::RenderPass<'_>, edges: Range<usize>) {
        if edges.is_empty() || self.no_lines {
            return;
        }
        // Reading the flags costs a little on every edge: only while a
        // node is hidden.
        if self.any_hidden {
            pass.set_pipeline(&self.hiding_edges);
            pass.set_vertex_buffer(2, self.flags.slice(..));
        } else {
            pass.set_pipeline(&self.edges);
        }
        pass.set_vertex_buffer(0, self.x.slice(..));
        pass.set_vertex_buffer(1, self.y.slice(..));
        pass.set_index_buffer(self.lines.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(2 * edges.start as u32..2 * edges.end as u32, 0, 0..1);
    }

    /// These instances of the pass over every node, into `pass`: of the
    /// nodes in view while those are drawn alone, else of every node. The
    /// run starts where the buffers are bound from, not at a first
    /// instance, which WebGL2 does not have.
    fn pass_nodes(&self, pass: &mut wgpu::RenderPass<'_>, nodes: Range<usize>) {
        let total = self.nodes_drawn() as usize;
        let nodes = nodes.start.min(total)..nodes.end.min(total);
        if nodes.is_empty() {
            return;
        }
        let count = (nodes.end - nodes.start) as u32;
        if self.culling {
            let bytes = nodes.start as u64 * FRONT_STRIDE..nodes.end as u64 * FRONT_STRIDE;
            pass.set_pipeline(&self.culled_nodes);
            pass.set_vertex_buffer(0, self.culled.buffer.slice(bytes));
        } else {
            let from = nodes.start as u64 * NODE_STRIDE;
            pass.set_pipeline(&self.nodes);
            pass.set_vertex_buffer(0, self.x.slice(from..));
            pass.set_vertex_buffer(1, self.y.slice(from..));
            pass.set_vertex_buffer(2, self.radius.slice(from..));
            pass.set_vertex_buffer(3, self.color.slice(from..));
            pass.set_vertex_buffer(4, self.flags.slice(from..));
        }
        pass.draw(0..6, 0..count);
    }

    /// A render pass into `target`, over what it holds or over the
    /// background.
    fn pass<'e>(
        &self,
        encoder: &'e mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clear: bool,
    ) -> wgpu::RenderPass<'e> {
        let load = match clear {
            true => wgpu::LoadOp::Clear(self.background),
            false => wgpu::LoadOp::Load,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("frame"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass
    }

    /// Draw a frame into `target` as `camera` sees it: `under`, and over it
    /// the highlighted edges and the nodes in front. Without a detail
    /// texture ([`Renderer::make_detail`]), what `under` asks of it is
    /// drawn from the buffers instead.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_over(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        camera: &Camera,
        draw_nodes: bool,
        radius_scale: f32,
        under: Under,
    ) {
        let all = self.n_indices as usize / 2;
        let everything = Under::Live {
            edges: all,
            some_nodes: None,
        };
        let under = match (under, &self.detail) {
            (Under::Detail, None) => everything,
            (
                Under::Both {
                    edges, some_nodes, ..
                },
                None,
            ) => Under::Live { edges, some_nodes },
            (under, _) => under,
        };
        // Where the texture goes, and what is drawn from the buffers.
        let (detail, live) = match under {
            Under::Live { edges, some_nodes } => (None, Some((edges, some_nodes))),
            Under::Detail => (Some([1.0, 1.0, 0.0, 0.0]), None),
            Under::Both {
                from,
                edges,
                some_nodes,
            } => (Some(detail_place(&from, camera)), Some((edges, some_nodes))),
        };
        let edges = live.map_or(all, |(edges, _)| edges.min(all));
        let u = self.uniforms_for(
            camera,
            radius_scale,
            edges,
            detail.unwrap_or([1.0, 1.0, 0.0, 0.0]),
        );
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame"),
        });
        // The edges as a field of dots, all of them or fading in over the
        // lines. A detail texture seen from another camera is then not
        // drawn: the field has a count of its own, which stays sharp.
        let look = self.look(camera);
        let field = (self.field.as_ref()).filter(|_| look.tone.dots > 0.0);
        let only_field = field.is_some() && look.tone.dots >= 1.0;
        if let Some(field) = field {
            match under {
                Under::Detail => field.place(queue, &look),
                _ => {
                    let kept = match &under {
                        Under::Both { from, .. } => Some(from),
                        _ => None,
                    };
                    let from = self.field_edges();
                    field.frame(device, queue, &mut encoder, &look, &from, edges, all, kept);
                }
            }
        }
        {
            let mut pass = self.pass(&mut encoder, target, true);
            let detail = detail.filter(|_| field.is_none() || under == Under::Detail);
            if let (Some(_), Some(texture)) = (detail, &self.detail) {
                pass.set_pipeline(match under {
                    Under::Detail => &self.detail_copy,
                    _ => &self.detail_scaled,
                });
                pass.set_bind_group(1, &texture.bind_group, &[]);
                pass.draw(0..6, 0..1);
            }
            match live {
                Some(_) if only_field => {}
                Some((_, some_nodes)) => {
                    self.pass_edges(&mut pass, 0..edges);
                    // A frame that leaves edges out leaves out marks too: a
                    // quad costs what three edges do.
                    let most = if edges < all { edges / 3 } else { usize::MAX };
                    self.pass_marks(&mut pass, most.min(u32::MAX as usize) as u32);
                    if let Some(some) = some_nodes {
                        // A moving frame: the largest nodes alone, never
                        // the nodes in view as well.
                        let some = (some as u32).min(self.some.len);
                        if draw_nodes && some > 0 {
                            pass.set_pipeline(&self.culled_nodes);
                            pass.set_vertex_buffer(0, self.some.slice());
                            pass.draw(0..6, 0..some);
                        }
                    } else if draw_nodes {
                        // Every node, or the nodes in view alone.
                        self.pass_nodes(&mut pass, 0..self.nodes_drawn() as usize);
                    }
                }
                // The nodes the texture has no copy of.
                None if draw_nodes && self.patch.len > 0 && !only_field => {
                    pass.set_pipeline(&self.culled_nodes);
                    pass.set_vertex_buffer(0, self.patch.slice());
                    pass.draw(0..6, 0..self.patch.len);
                }
                None => {}
            }
            if let Some(field) = field {
                if under != Under::Detail {
                    field.pass(&mut pass);
                }
                if draw_nodes {
                    field.pass_landmarks(&mut pass);
                }
                pass.set_bind_group(0, &self.bind_group, &[]);
            }
            if self.wide.len > 0 {
                if self.wide_weighted.len > 0 {
                    pass.set_pipeline(&self.weighted_edges);
                    pass.set_vertex_buffer(0, self.wide_weighted.slice());
                    pass.draw(0..6, 0..self.wide_weighted.len);
                } else {
                    pass.set_pipeline(&self.wide_edges);
                    pass.set_vertex_buffer(0, self.wide.slice());
                    pass.draw(0..6, 0..self.wide.len);
                }
                if self.wide_arrows.len > 0 {
                    pass.set_pipeline(&self.arrowheads);
                    pass.set_vertex_buffer(0, self.wide_arrows.slice());
                    pass.draw(0..6, 0..self.wide_arrows.len);
                }
            }
            if self.ghost_wide.len > 0 {
                pass.set_pipeline(&self.ghost_edges);
                pass.set_vertex_buffer(0, self.ghost_wide.slice());
                pass.draw(0..6, 0..self.ghost_wide.len);
            }
            if draw_nodes && self.front.len > 0 {
                pass.set_pipeline(&self.front_nodes);
                pass.set_vertex_buffer(0, self.front.slice());
                pass.draw(0..6, 0..self.front.len);
            }
            if draw_nodes && self.fresh.len > 0 {
                pass.set_pipeline(&self.ghost_nodes);
                pass.set_vertex_buffer(0, self.fresh.slice());
                pass.draw(0..6, 0..self.fresh.len);
            }
            if self.ghost.len > 0 {
                pass.set_pipeline(&self.ghost_nodes);
                pass.set_vertex_buffer(0, self.ghost.slice());
                pass.draw(0..6, 0..self.ghost.len);
            }
        }
        queue.submit([encoder.finish()]);
    }

    /// Have a detail texture of `width` x `height` pixels: a new one, with
    /// nothing drawn in it, unless there is one of that size. Returns
    /// whether it is new.
    pub fn make_detail(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        let size = (width.max(1), height.max(1));
        if self.detail.as_ref().is_some_and(|d| d.size == size) {
            return false;
        }
        // The old one first: never two at once.
        self.detail = None;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("detail"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("detail"),
            layout: &self.detail_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.detail_sampler),
                },
            ],
        });
        self.detail = Some(Detail {
            texture,
            view,
            bind_group,
            size,
        });
        true
    }

    /// Destroy the detail texture, if there is one: its memory is the
    /// GPU's again at once.
    pub fn release_detail(&mut self) {
        self.detail = None;
    }

    /// The detail texture's size in pixels, if there is one.
    pub fn detail_size(&self) -> Option<(u32, u32)> {
        self.detail.as_ref().map(|d| d.size)
    }

    /// Draw `slice` into the detail texture as `camera` sees it, over what
    /// the texture holds, or over the background if `clear`: one run of
    /// what [`Renderer::draw`] puts under the highlighted edges. Every
    /// edge and then every instance of the node pass, a slice after
    /// another with the first clearing, leave the pixels one
    /// [`Renderer::draw`] leaves there. Nothing is drawn without a
    /// texture ([`Renderer::make_detail`]).
    pub fn draw_slice(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        radius_scale: f32,
        clear: bool,
        slice: &Slice,
    ) {
        let Some(detail) = &self.detail else {
            return;
        };
        let all = self.n_indices as usize / 2;
        let u = self.uniforms_for(camera, radius_scale, all, [1.0, 1.0, 0.0, 0.0]);
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("slice"),
        });
        let look = self.look(camera);
        let field = (self.field.as_ref()).filter(|_| look.tone.dots > 0.0);
        let only_field = field.is_some() && look.tone.dots >= 1.0;
        // The run is counted; the last makes the dots, over the lines.
        let mut dots = None;
        if let (Some(field), Slice::Edges(edges)) = (field, slice) {
            let run = edges.start.min(all)..edges.end.min(all);
            let last = run.end == all;
            let from = self.field_edges();
            let first = run.start == 0;
            field.keep(device, queue, &mut encoder, &look, &from, run, first, last);
            dots = last.then_some(field);
        }
        {
            let mut pass = self.pass(&mut encoder, &detail.view, clear);
            match slice {
                Slice::Edges(edges) => {
                    if !only_field {
                        self.pass_edges(&mut pass, edges.start.min(all)..edges.end.min(all));
                    }
                    if let Some(field) = dots {
                        field.pass(&mut pass);
                    }
                }
                Slice::Nodes(nodes) => {
                    // The marks are between the edges and the nodes.
                    if nodes.start == 0 {
                        self.pass_marks(&mut pass, u32::MAX);
                    }
                    self.pass_nodes(&mut pass, nodes.clone())
                }
                Slice::Nothing => {}
            }
        }
        queue.submit([encoder.finish()]);
    }

    /// Draw these nodes over the detail texture ([`Under::Detail`]), by
    /// the pass over every node's rules: the nodes that pass draws now and
    /// the texture has no copy of, 20 bytes each.
    pub fn set_patch_nodes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        nodes: &[FrontNode],
    ) {
        self.patch.set(device, queue, nodes);
    }

    /// How many nodes are drawn over the detail texture.
    pub fn patch_nodes(&self) -> u32 {
        self.patch.len
    }
}

/// Where a texture drawn for the camera `from` goes in a frame of `to`:
/// its half-size in clip units, x and y, then its centre. A world point
/// `p` is at `(p - from.center) * from_scale` in the texture and at
/// `(p - to.center) * to_scale` in the frame.
fn detail_place(from: &Camera, to: &Camera) -> [f32; 4] {
    let scale = |c: &Camera| {
        let s = c.pixels_per_unit;
        (2.0 * s / c.viewport.0, 2.0 * s / c.viewport.1)
    };
    let (from_scale, to_scale) = (scale(from), scale(to));
    [
        to_scale.0 / from_scale.0,
        to_scale.1 / from_scale.1,
        (from.center.0 - to.center.0) * to_scale.0,
        (from.center.1 - to.center.1) * to_scale.1,
    ]
}

/// Flags as the GPU holds them: four bytes a node, the flags byte first.
fn flag_bytes(flags: &[u8]) -> Vec<u8> {
    flags.iter().flat_map(|&f| [f, 0, 0, 0]).collect()
}

/// `0xRRGGBBAA` colours as the bytes `Unorm8x4` reads: R, G, B, A.
fn rgba_bytes(colors: &[u32]) -> Vec<u8> {
    colors.iter().flat_map(|c| c.to_be_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_is_valid_wgsl() {
        let module = naga::front::wgsl::parse_str(&shader_source()).expect("WGSL parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("WGSL validates");
    }

    #[test]
    fn the_uniforms_are_laid_out_as_wgsl_lays_them_out() {
        // vec4 aligns to 16 bytes: edge_color follows radius_scale at 32,
        // and the four scalars after the colours fill the last 16.
        assert_eq!(std::mem::size_of::<Uniforms>(), 192);
        assert_eq!(std::mem::offset_of!(Uniforms, ratio), 176);
        assert_eq!(std::mem::offset_of!(Uniforms, detail), 160);
        assert_eq!(std::mem::offset_of!(Uniforms, edge_color), 32);
        assert_eq!(std::mem::offset_of!(Uniforms, highlight_color), 48);
        assert_eq!(std::mem::offset_of!(Uniforms, selection_color), 64);
        assert_eq!(std::mem::offset_of!(Uniforms, pin_color), 80);
        assert_eq!(std::mem::offset_of!(Uniforms, agent_color), 96);
        assert_eq!(std::mem::offset_of!(Uniforms, ghost_color), 112);
        assert_eq!(std::mem::offset_of!(Uniforms, background), 128);
        assert_eq!(std::mem::offset_of!(Uniforms, dim_rest), 144);
        assert_eq!(std::mem::offset_of!(Uniforms, min_front_radius), 156);
    }

    #[test]
    fn the_shader_has_every_entry_point_the_pipelines_name() {
        let module = naga::front::wgsl::parse_str(&shader_source()).expect("WGSL parses");
        let names: Vec<&str> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        for name in [
            "edge_vs",
            "edge_fs",
            "hiding_edge_vs",
            "hiding_edge_fs",
            "node_vs",
            "front_node_vs",
            "node_fs",
            "wide_vs",
            "wide_fs",
            "weight_vs",
            "weight_fs",
            "arrow_vs",
            "arrow_fs",
            "ghost_node_vs",
            "ghost_node_fs",
            "ghost_edge_fs",
        ] {
            assert!(names.contains(&name), "{name} is missing from {names:?}");
        }
    }

    #[test]
    fn a_node_in_front_is_twenty_bytes_laid_out_as_its_pipeline_reads_them() {
        assert_eq!(FRONT_STRIDE, 20);
        let node = FrontNode::new(1.0, 2.0, 3.0, 0x11223344, 0x50);
        let bytes: &[u8] = bytemuck::bytes_of(&node);
        assert_eq!(&bytes[8..12], &3.0f32.to_ne_bytes());
        assert_eq!(&bytes[12..], &[0x11, 0x22, 0x33, 0x44, 0x50, 0, 0, 0]);
        // A ghost's kind is its second flags byte: no flag of the node's.
        let ghost = FrontNode::ghost(1.0, 2.0, 3.0, true);
        assert_eq!(ghost.flags, [0, GHOST_GOING, 0, 0]);
        assert_eq!(
            FrontNode::ghost(0.0, 0.0, 1.0, false).flags[1],
            GHOST_COMING
        );
    }

    #[test]
    fn a_mark_is_thirty_two_bytes_laid_out_as_its_pipeline_reads_them() {
        assert_eq!(MARK_STRIDE, 32);
        assert_eq!(std::mem::offset_of!(EdgeMark, size), 16);
        assert_eq!(std::mem::offset_of!(EdgeMark, gap), 28);
    }

    #[test]
    fn buffers_grow_by_doubling_and_only_when_they_must() {
        assert_eq!(grown_capacity(1024, 1000), 1024);
        assert_eq!(grown_capacity(1024, 1024), 1024);
        assert_eq!(grown_capacity(1024, 1025), 2048);
        // A view made for exactly its graph has no room: the first addition
        // takes it to the next power of two.
        assert_eq!(grown_capacity(1_000_000, 1_000_300), 1 << 20);
        assert_eq!(grown_capacity(0, 1), 1);
        // A view that takes deltas starts with room: a million edges with
        // room for 48,576 more, and the karate club's 78 for 178.
        assert_eq!(starting_capacity(1_000_000), 1 << 20);
        assert_eq!(starting_capacity(1 << 20), 1 << 21);
        assert_eq!(starting_capacity(78), 256);
        assert_eq!(starting_capacity(0), 64);
        // A thousand additions of 300 edges grow a million-edge buffer once.
        let (mut capacity, mut grows) = (1_000_000, 0);
        for step in 1..=1000 {
            let next = grown_capacity(capacity, 1_000_000 + 300 * step);
            grows += u32::from(next != capacity);
            capacity = next;
        }
        assert_eq!((capacity, grows), (1 << 21, 2));
    }

    #[test]
    fn the_detail_texture_follows_the_camera() {
        let from = Camera {
            center: (10.0, -4.0),
            pixels_per_unit: 2.0,
            viewport: (800.0, 600.0),
        };
        // The same camera: over the whole canvas, exactly.
        assert_eq!(detail_place(&from, &from), [1.0, 1.0, 0.0, 0.0]);
        // Panned 80 pixels right and 30 down (the drawing follows the
        // drag): a fifth of the clip's width right, a tenth of its height
        // down.
        let mut to = from;
        to.pan(80.0, 30.0);
        let [sx, sy, ox, oy] = detail_place(&from, &to);
        assert_eq!((sx, sy), (1.0, 1.0));
        assert!(
            (ox - 0.2).abs() < 1e-6 && (oy + 0.1).abs() < 1e-6,
            "{ox} {oy}"
        );
        // Zoomed in twice about the canvas's middle: twice the size, still
        // centred. About a corner: the corner stays put.
        let mut to = from;
        to.zoom(2.0, 400.0, 300.0);
        assert_eq!(detail_place(&from, &to), [2.0, 2.0, 0.0, 0.0]);
        let mut to = from;
        to.zoom(2.0, 0.0, 0.0);
        let [sx, sy, ox, oy] = detail_place(&from, &to);
        // The texture's top left corner, at clip (-1, 1), is the frame's.
        assert!((-sx + ox + 1.0).abs() < 1e-5 && (sy + oy - 1.0).abs() < 1e-5);
    }

    #[test]
    fn flags_are_uploaded_four_bytes_a_node() {
        assert_eq!(flag_bytes(&[1, 0x60]), vec![1, 0, 0, 0, 0x60, 0, 0, 0]);
    }

    #[test]
    fn colours_are_uploaded_as_rgba_bytes() {
        assert_eq!(rgba_bytes(&[0x11223344]), vec![0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn nodes_shrink_only_when_they_would_cover_the_canvas() {
        assert_eq!(node_radius_scale(&[3.0; 34], 800.0, 600.0, 0.08), 1.0);
        let crowded = node_radius_scale(&vec![1.5; 131_072], 1000.0, 700.0, 0.08);
        assert!((0.15..0.5).contains(&crowded), "{crowded}");
        assert_eq!(node_radius_scale(&[], 800.0, 600.0, 0.08), 1.0);
    }

    #[test]
    fn edges_get_lighter_as_they_pile_up() {
        let sparse = default_edge_alpha(34, 78);
        let dense = default_edge_alpha(131_072, 1_000_000);
        assert!(sparse > dense, "{sparse} > {dense}");
        assert!((0.03..=0.6).contains(&dense));
    }
}
