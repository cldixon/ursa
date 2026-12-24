//! How an edge says which way it goes and how heavy it is (URSA-27): the
//! arrowheads and the edges drawn as wide as their weight, as instances for
//! the renderer. No GPU.
//!
//! The edges are a line list, a pixel wide and all of one ink, because a
//! million of them share the nodes' position buffers and have nothing of
//! their own on the GPU. An arrowhead or a width needs something of its
//! own, so both are instanced quads ([`EdgeMark`], 32 bytes), and few:
//!
//! - **By weight.** A graph of up to [`MOST`] edges is drawn as quads alone,
//!   every edge from the least width and ink to the most. A larger one keeps
//!   its lines and has its [`MOST`] heaviest edges over them.
//! - **Arrowheads.** A graph of up to [`MOST`] edges has one on each. A
//!   larger one has them once the view rests with at most [`MOST`] edges
//!   that end in view: zoomed out there are too many to read. The shader
//!   leaves out an arrowhead whose edge is too short on the canvas for it.
//!
//! The weight is the root of where a value lies between the least and the
//! greatest: values of a network are mostly small, and their square roots
//! can be told apart.

use bytemuck::{Pod, Zeroable};

use crate::scene::Camera;

/// The most edges drawn by weight, and the most arrowheads.
pub const MOST: usize = 5000;

/// The most arrowheads on the selection's edges and the highlighted ones.
pub const MOST_WIDE: usize = 2000;

/// How much larger an arrowhead is for each pixel of its edge's width.
pub const ARROW_PER_WIDTH: f32 = 1.1;

/// A quad along an edge, or the arrowhead at its end.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct EdgeMark {
    /// `x, y` of the edge's source and then its destination.
    pub ends: [f32; 4],
    /// In pixels: a quad's width, or an arrowhead's length.
    pub size: f32,
    /// How strong its ink is, from 0 to 1; negative is that much of the
    /// highlight colour in place of the edges' ink.
    pub alpha: f32,
    /// An arrowhead's destination's radius, in pixels before the view's
    /// shrinking.
    pub radius: f32,
    /// How far from that disc an arrowhead stops, in pixels.
    pub gap: f32,
}

/// The edges' weights, as they are drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Weights {
    /// Each edge's place from the lightest, 0, to the heaviest, 1. An edge
    /// with no weight is as light as can be.
    share: Vec<f32>,
    /// The heaviest edges, heaviest first (then by index): at most [`MOST`].
    heaviest: Vec<u32>,
    /// The widths of the lightest and the heaviest, in pixels.
    width: (f32, f32),
}

impl Weights {
    /// `values`, one an edge, drawn from `least` to `most` pixels wide.
    /// `None` when no edge has a weight.
    pub fn new(values: &[f32], least: f32, most: f32) -> Option<Self> {
        let finite = || values.iter().copied().filter(|v| v.is_finite());
        let (lo, hi) = finite().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        });
        if lo > hi {
            return None;
        }
        let share: Vec<f32> = values
            .iter()
            .map(|&v| match v.is_finite() {
                false => 0.0,
                // All alike: neither light nor heavy.
                true if hi <= lo => 0.25,
                true => ((v - lo) / (hi - lo)).sqrt(),
            })
            .collect();
        let first =
            |a: &u32, b: &u32| (share[*b as usize].total_cmp(&share[*a as usize])).then(a.cmp(b));
        let mut heaviest: Vec<u32> = (0..values.len() as u32).collect();
        if heaviest.len() > MOST {
            heaviest.select_nth_unstable_by(MOST, first);
            heaviest.truncate(MOST);
            heaviest.shrink_to_fit();
        }
        heaviest.sort_unstable_by(first);
        Some(Self {
            share,
            heaviest,
            width: (least, most.max(least)),
        })
    }

    /// Edge `e`'s share; 0 for an edge added since.
    fn share(&self, e: u32) -> f32 {
        self.share.get(e as usize).copied().unwrap_or(0.0)
    }

    pub fn width(&self, e: u32) -> f32 {
        let (least, most) = self.width;
        least + (most - least) * self.share(e)
    }

    /// An edge's ink, where one with no weight has `alpha`: a light edge
    /// recedes and a heavy one comes forward.
    fn alpha(&self, e: u32, alpha: f32) -> f32 {
        let heavy = (2.2 * alpha).clamp(0.35, 0.7);
        let light = 0.75 * alpha;
        light + (heavy - light) * self.share(e)
    }
}

/// The scene as the marks read it.
pub struct Edges<'a> {
    pub src: &'a [u32],
    pub dst: &'a [u32],
    pub x: &'a [f32],
    pub y: &'a [f32],
    pub radius: &'a [f32],
    /// The ink of an edge with no weight.
    pub alpha: f32,
}

impl Edges<'_> {
    fn ends(&self, e: u32) -> [f32; 4] {
        let (s, d) = (self.src[e as usize], self.dst[e as usize]);
        let (s, d) = (s as usize, d as usize);
        [self.x[s], self.y[s], self.x[d], self.y[d]]
    }

    /// Every edge's index, if they are few enough to mark them all.
    pub fn all(&self) -> Option<std::ops::Range<u32>> {
        (self.src.len() <= MOST).then_some(0..self.src.len() as u32)
    }

    /// The quads of the edges by weight, heaviest first. `gone` says an edge
    /// is not drawn.
    pub fn by_weight(&self, weights: &Weights, gone: impl Fn(u32) -> bool) -> Vec<EdgeMark> {
        let m = self.src.len() as u32;
        // Edges added since the weights were given, after them all.
        let new = match self.all() {
            Some(_) => (weights.share.len() as u32).min(m)..m,
            None => 0..0,
        };
        (weights.heaviest.iter().copied().filter(|&e| e < m))
            .chain(new)
            .filter(|&e| !gone(e))
            .map(|e| EdgeMark {
                ends: self.ends(e),
                size: weights.width(e),
                alpha: weights.alpha(e, self.alpha),
                radius: 0.0,
                gap: 0.0,
            })
            .collect()
    }

    /// The arrowheads of `edges`, each `length` pixels long and more on a
    /// wide edge. An edge from a node to itself has none.
    pub fn arrows(
        &self,
        edges: impl Iterator<Item = u32>,
        weights: Option<&Weights>,
        length: f32,
        gone: impl Fn(u32) -> bool,
    ) -> Vec<EdgeMark> {
        edges
            .filter(|&e| self.src[e as usize] != self.dst[e as usize] && !gone(e))
            .map(|e| {
                let (width, alpha) = match weights {
                    Some(w) => (w.width(e), w.alpha(e, self.alpha)),
                    None => (0.0, self.alpha),
                };
                EdgeMark {
                    ends: self.ends(e),
                    size: length + ARROW_PER_WIDTH * width,
                    alpha: (1.5 * alpha + 0.1).min(0.95),
                    radius: self.radius[self.dst[e as usize] as usize],
                    gap: 1.0,
                }
            })
            .collect()
    }

    /// The edges that end in view, if they are at most [`MOST`]: one pass
    /// over the edges, which stops when there are more.
    pub fn ending_in_view(&self, camera: &Camera) -> Option<Vec<u32>> {
        let (w, h) = camera.viewport;
        let (x0, y0) = camera.to_world(0.0, 0.0);
        let (x1, y1) = camera.to_world(w, h);
        let (left, right) = (x0.min(x1), x0.max(x1));
        let (low, high) = (y0.min(y1), y0.max(y1));
        let mut found = Vec::new();
        for (e, &d) in self.dst.iter().enumerate() {
            let (x, y) = (self.x[d as usize], self.y[d as usize]);
            if x >= left && x <= right && y >= low && y <= high {
                if found.len() == MOST {
                    return None;
                }
                found.push(e as u32);
            }
        }
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_run_from_the_least_to_the_greatest_by_their_root() {
        let w = Weights::new(&[1.0, 5.0, f32::NAN, 2.0], 1.0, 5.0).unwrap();
        assert_eq!((w.width(0), w.width(1), w.width(3)), (1.0, 5.0, 3.0));
        // With no weight, and past the end: the lightest.
        assert_eq!((w.width(2), w.width(9)), (1.0, 1.0));
        assert_eq!(w.heaviest, [1, 3, 0, 2]);
        assert!(w.alpha(1, 0.2) > w.alpha(3, 0.2) && w.alpha(3, 0.2) > w.alpha(0, 0.2));
        assert!(w.alpha(1, 0.6) <= 0.7);
        assert_eq!(Weights::new(&[f32::NAN; 3], 1.0, 5.0), None);
        assert_eq!(Weights::new(&[], 1.0, 5.0), None);
        let alike = Weights::new(&[3.0, 3.0], 1.0, 5.0).unwrap();
        assert_eq!(alike.width(0), 2.0);
    }

    /// `m` edges from node 0 to nodes 1, 2, … along x, a unit apart.
    #[allow(clippy::type_complexity)]
    fn star(m: usize) -> (Vec<u32>, Vec<u32>, Vec<f32>, Vec<f32>, Vec<f32>) {
        let x = (0..=m).map(|i| i as f32).collect();
        let dst = (1..=m as u32).collect();
        (vec![0; m], dst, x, vec![0.0; m + 1], vec![3.0; m + 1])
    }

    #[test]
    fn a_small_graph_is_marked_whole_and_a_large_one_by_its_heaviest() {
        for m in [10, MOST, MOST + 1] {
            let (src, dst, x, y, radius) = star(m);
            let edges = Edges {
                src: &src,
                dst: &dst,
                x: &x,
                y: &y,
                radius: &radius,
                alpha: 0.3,
            };
            assert_eq!(edges.all().is_some(), m <= MOST);
            let values: Vec<f32> = (0..m).map(|e| e as f32).collect();
            let w = Weights::new(&values, 1.0, 4.0).unwrap();
            let quads = edges.by_weight(&w, |_| false);
            assert_eq!(quads.len(), m.min(MOST));
            assert_eq!(quads[0].ends, [0.0, 0.0, m as f32, 0.0]);
            assert_eq!(quads[0].size, 4.0);
            assert_eq!(
                edges.by_weight(&w, |e| e as usize == m - 1).len(),
                m.min(MOST) - 1
            );
        }
    }

    #[test]
    fn arrowheads_are_those_of_the_edges_that_end_in_view() {
        let (mut src, dst, x, y, radius) = star(MOST + 100);
        src[1] = 2;
        let edges = Edges {
            src: &src,
            dst: &dst,
            x: &x,
            y: &y,
            radius: &radius,
            alpha: 0.3,
        };
        let mut camera = Camera {
            center: (100.0, 0.0),
            pixels_per_unit: 10.0,
            viewport: (100.0, 100.0),
        };
        // 95 to 105, both ends included.
        let found = edges.ending_in_view(&camera).unwrap();
        assert_eq!(found, (94..=104).collect::<Vec<u32>>());
        camera.pixels_per_unit = 0.001;
        assert_eq!(edges.ending_in_view(&camera), None);
        // Edge 1 is a loop, and has none.
        let arrows = edges.arrows(0..3, None, 8.0, |_| false);
        assert_eq!(arrows.len(), 2);
        assert_eq!((arrows[0].size, arrows[0].radius), (8.0, 3.0));
    }
}
