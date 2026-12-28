//! A view's edge marks and labels: [`crate::marks`] and [`crate::labels`]
//! kept in step with the scene.

use std::collections::HashMap;

use crate::highlight::{flag, fresh_reach, other_reach, MARK_REACH};
use crate::labels::{choose, tier, Ask, Placed, PLAIN};
use crate::marks::{EdgeMark, Edges, Weights, ARROW_PER_WIDTH, MOST_WIDE};
use crate::scene::Camera;

use super::View;

/// The most edges read to find the highlighted ones' weights: in a larger
/// graph they are all of one width.
const MOST_READ: usize = 200_000;

/// What a view knows of its edges' marks.
#[derive(Default)]
pub(super) struct Marked {
    weights: Option<Weights>,
    /// An arrowhead's length in pixels; 0 for none.
    arrow: f32,
    /// What the renderer holds is of positions, styles or edges since
    /// changed.
    pub(super) stale: bool,
    /// The camera the arrowheads were gathered for, in a graph too large to
    /// have one on every edge.
    gathered: Option<Camera>,
}

impl View {
    /// Draw the edges as wide as their weight (URSA-27): `values`, one an
    /// edge (NaN for none), from `least` to `most` pixels, and fainter to
    /// stronger; `None` draws them all alike again. A graph of more than
    /// [`crate::marks::MOST`] edges has that many of its heaviest so, over
    /// the lines of the rest.
    pub fn set_edge_weights(&mut self, values: Option<&[f32]>, least: f32, most: f32) {
        self.marked.weights = values.and_then(|v| Weights::new(v, least, most));
        self.marks_changed();
    }

    /// Draw an arrowhead at each edge's destination, `length` pixels long,
    /// where there is room to read it ([`crate::marks`]); 0 for none.
    pub fn set_arrows(&mut self, length: f32) {
        self.marked.arrow = if length > 0.0 { length } else { 0.0 };
        self.marks_changed();
    }

    fn marks_changed(&mut self) {
        self.marked.stale = true;
        self.forget_detail();
        self.detail.stale = true;
    }

    fn marked_edges(&self) -> Edges<'_> {
        let (src, dst) = self.edges();
        Edges {
            src,
            dst,
            x: &self.x,
            y: &self.y,
            radius: &self.style.radius,
            alpha: self.renderer.edge_alpha,
        }
    }

    /// Give the renderer the edges by weight, and the arrowheads of a small
    /// graph, if they are not as the scene is now.
    pub(super) fn refresh_marks(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !std::mem::take(&mut self.marked.stale) {
            return;
        }
        self.marked.gathered = None;
        let edges = self.marked_edges();
        let gone = |e| self.edge_is_gone(e);
        let weights = self.marked.weights.as_ref();
        let quads = weights.map_or_else(Vec::new, |w| edges.by_weight(w, gone));
        let every = weights.is_some() && edges.all().is_some();
        let arrows = match edges.all() {
            Some(all) if self.marked.arrow > 0.0 => {
                edges.arrows(all, weights, self.marked.arrow, gone)
            }
            _ => Vec::new(),
        };
        self.renderer
            .set_weighted_edges(device, queue, &quads, every);
        self.renderer.set_arrows(device, queue, &arrows);
        self.upload_highlight_marks(device, queue);
    }

    /// In a graph too large to have an arrowhead on every edge: those of
    /// the edges that end in view, if they are few enough. For a view at
    /// rest: it reads every edge, once for each camera it rests at.
    pub(super) fn arrows_in_view(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.marked.arrow <= 0.0
            || self.marked.gathered == Some(self.camera)
            || self.marked_edges().all().is_some()
        {
            return;
        }
        self.marked.gathered = Some(self.camera);
        let edges = self.marked_edges();
        let found = edges.ending_in_view(&self.camera).unwrap_or_default();
        let arrows = edges.arrows(
            found.into_iter(),
            self.marked.weights.as_ref(),
            self.marked.arrow,
            |e| self.edge_is_gone(e),
        );
        self.renderer.set_arrows(device, queue, &arrows);
    }

    /// The marks of the highlighted edges and the selection's, if they are
    /// few enough to tell apart: their arrowheads, and their widths by
    /// weight, a little wider than the same edge is without the highlight.
    pub(super) fn upload_highlight_marks(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let n = self.renderer.highlight_edges() as usize;
        let few = n > 0 && n <= MOST_WIDE;
        let thick = self.renderer.highlight_width;
        let pairs: Vec<(u32, u32)> = match few {
            true => self.highlight.shown_edges().collect(),
            false => Vec::new(),
        };
        // Highlighted edges are their ends alone: the heaviest edge between
        // the two says how wide one is.
        let mut widths: HashMap<(u32, u32), f32> = HashMap::new();
        let (src, dst) = self.edges();
        if let Some(weights) = (self.marked.weights.as_ref()).filter(|_| src.len() <= MOST_READ) {
            widths.extend(pairs.iter().map(|&p| (p, 0.0)));
            for (e, (&s, &d)) in src.iter().zip(dst).enumerate() {
                // Most edges have no highlighted end.
                if let Some(width) = widths.get_mut(&(s, d)) {
                    *width = width.max(weights.width(e as u32));
                }
            }
        }
        let mark = |(s, d): (u32, u32), size: f32| EdgeMark {
            ends: {
                let (s, d) = (s as usize, d as usize);
                [self.x[s], self.y[s], self.x[d], self.y[d]]
            },
            size,
            alpha: -1.0,
            radius: self.style.radius[d as usize],
            gap: 2.0,
        };
        let width = |p: &(u32, u32)| widths.get(p).map_or(thick, |w| w + 0.4 * thick);
        let by_weight = pairs.iter().filter(|_| !widths.is_empty());
        let edges: Vec<EdgeMark> = by_weight.map(|p| mark(*p, width(p))).collect();
        let arrows: Vec<EdgeMark> = pairs
            .iter()
            .filter(|(s, d)| s != d && self.marked.arrow > 0.0)
            .map(|p| mark(*p, self.marked.arrow + ARROW_PER_WIDTH * width(p)))
            .collect();
        self.renderer
            .set_highlight_marks(device, queue, &edges, &arrows);
    }

    /// How many edges are drawn by weight, how many arrowheads there are,
    /// and how many on the highlighted edges.
    pub fn marks(&self) -> (u32, u32, u32) {
        self.renderer.marks()
    }

    /// The labels to draw (URSA-26, [`choose`]): of the nodes in view, as
    /// many as `budget` and the room allow, each `height` pixels high and as
    /// wide as `width` says its text is. `width` is asked of the nodes
    /// tried alone. None while a level or a cut is drawn: its discs are not
    /// the graph's nodes.
    pub fn labels(
        &mut self,
        budget: usize,
        height: f32,
        gap: f32,
        width: impl FnMut(u32) -> f32,
    ) -> Vec<Placed> {
        if self.draws_level() || !self.draw_nodes {
            return Vec::new();
        }
        let ask = Ask {
            budget,
            height,
            gap,
            inset: self.fit_inset,
        };
        let shown = |node: u32| self.labelled.binary_search(&node).is_ok();
        let (flags, ratio) = (self.highlight.flags(), self.renderer.pixel_ratio);
        let ring = |node: u32, radius: f32| {
            let new = self.fresh.0.binary_search(&node).is_ok();
            let other = flags[node as usize] & flag::OTHER != 0;
            let ring = if other {
                other_reach(radius, ratio)
            } else {
                0.0
            };
            (
                if new {
                    ring.max(fresh_reach(radius, ratio))
                } else {
                    ring
                },
                new,
            )
        };
        // Over a field of dots the nodes that are drawn are named, and those
        // pointed at: a name beside dots alone would be of nothing seen.
        let over = self.field_shown() >= 0.5;
        let named = |node: &u32| {
            !over
                || self.field.over.binary_search(node).is_ok()
                || tier(
                    flags[*node as usize],
                    self.fresh.0.binary_search(node).is_ok(),
                ) < PLAIN
        };
        let discs = self.discs();
        let (w, h) = self.camera.viewport;
        let (w, h, reach) = (f64::from(w), f64::from(h), f64::from(MARK_REACH));
        // The grid finds the nodes in view, once the positions rest.
        let grid = self.spatial.grid.as_ref().filter(|_| self.grid_is_fresh());
        let placed = match grid {
            Some(grid) => {
                let cells = discs.cells_in(grid, -reach, -reach, w + reach, h + reach);
                choose(
                    &discs,
                    grid.runs(cells).flatten().copied().filter(named),
                    &ask,
                    shown,
                    ring,
                    width,
                )
            }
            None => choose(
                &discs,
                (0..self.x.len() as u32).filter(named),
                &ask,
                shown,
                ring,
                width,
            ),
        };
        self.labelled = placed.iter().map(|p| p.node).collect();
        self.labelled.sort_unstable();
        placed
    }
}
