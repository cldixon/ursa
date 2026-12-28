//! The field of dots: where a graph's edges would pile up into a blot, they
//! are drawn as a lattice of dots, each as large as the edges through its
//! cell are many, in the colour of the nodes they join (URSA's graph look).
//! Where the edges are few enough to follow they are lines. This is what
//! that needs with no GPU: the lattice a camera sees, how crowded the
//! drawing is, and which nodes stand over the field. `field_render` draws it.
//!
//! **The lattice is the world's**, not the canvas's: its cells are squares
//! of a power of two world units, the smallest that are [`CELL_PX`] on
//! screen or more. So a pan moves the dots with the drawing, a zoom grows
//! them, and at each doubling a dot divides into four. A field drawn for
//! one camera is then the same cells for another, which is how a moving
//! frame shows every edge without drawing them again.

use crate::scene::Camera;

/// A dot's cell is at least this wide on screen, in CSS pixels, and less
/// than twice it.
pub const CELL_PX: f32 = 4.5;

/// Texels of the field across a cell, each way.
pub const SUB: u32 = 2;

/// Edges through a crowded cell from which the drawing is all lines (and
/// below), and to which it is all dots (and above).
const LINES_TO: f32 = 5.0;
const DOTS_FROM: f32 = 14.0;

/// Up to the first of these a graph's edges are lines, from the second they
/// may be dots; and the same for its edges a node, below [`MANY_EDGES`].
const FEW_EDGES: (f32, f32) = (1000.0, 4000.0);
const TREE_LIKE: (f32, f32) = (1.2, 2.0);
const MANY_EDGES: usize = 20_000;

/// The edges read to say how crowded the drawing is, and the bins along
/// each side they are counted in.
const SAMPLE: usize = 2048;
const BINS: usize = 40;

/// The most nodes that stand over the field, the most that are considered,
/// and the room between two of them, in CSS pixels.
const MOST_LANDMARKS: usize = 110;
const CANDIDATES: usize = 4096;
const LANDMARK_GAP: f32 = 13.0;

/// The cells a camera sees: `cols` by `rows`, from the world point
/// `origin` (the lowest x and y), each `cell` world units wide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lattice {
    pub origin: (f64, f64),
    pub cell: f64,
    pub cols: u32,
    pub rows: u32,
}

impl Lattice {
    /// The size, in cells, that holds what any camera sees on a canvas of
    /// `viewport` pixels, `ratio` of them a CSS pixel.
    pub fn size(viewport: (f32, f32), ratio: f32) -> (u32, u32) {
        let across = |px: f32| (px / (CELL_PX * ratio)).ceil() as u32 + 2;
        (across(viewport.0), across(viewport.1))
    }

    pub fn of(camera: &Camera, ratio: f32) -> Self {
        let zoom = f64::from(camera.pixels_per_unit).max(1e-30);
        let cell = (f64::from(CELL_PX * ratio) / zoom).log2().ceil().exp2();
        let (cols, rows) = Self::size(camera.viewport, ratio);
        // The canvas in the middle of the cells: up to half of them are
        // round it, for a pan to come to.
        let low = |center: f32, cells: u32| {
            (f64::from(center) / cell - 0.5 * f64::from(cells)).round() * cell
        };
        Self {
            origin: (low(camera.center.0, cols), low(camera.center.1, rows)),
            cell,
            cols,
            rows,
        }
    }

    /// Whether `other`'s canvas is all in these cells.
    pub fn covers(&self, other: &Camera) -> bool {
        let zoom = f64::from(other.pixels_per_unit).max(1e-30);
        let side = |center: f32, px: f32, low: f64, cells: u32| {
            let half = 0.5 * f64::from(px) / zoom;
            f64::from(center) - half >= low
                && f64::from(center) + half <= low + f64::from(cells) * self.cell
        };
        side(other.center.0, other.viewport.0, self.origin.0, self.cols)
            && side(other.center.1, other.viewport.1, self.origin.1, self.rows)
    }
}

/// How the edges are drawn at some zoom: how far they are dots (0, lines
/// alone, to 1, dots alone), and the edges through a cell that make a full
/// dot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tone {
    pub dots: f32,
    pub full: f32,
}

/// The tone of a drawing whose crowded parts have `density` of edge length
/// in a unit of area ([`density`]), on cells `cell` world units wide.
pub fn tone(density: f32, cell: f64) -> Tone {
    // A line through a cell is as long in it as the cell is wide, so this
    // is how many go through one.
    let crowd = (f64::from(density) * cell) as f32;
    if crowd.is_nan() || crowd <= LINES_TO {
        return Tone {
            dots: 0.0,
            full: DOTS_FROM,
        };
    }
    let t = ((crowd / LINES_TO).ln() / (DOTS_FROM / LINES_TO).ln()).clamp(0.0, 1.0);
    Tone {
        dots: t * t * (3.0 - 2.0 * t),
        full: crowd.max(DOTS_FROM),
    }
}

/// How far a graph of `n` nodes and `m` edges is one to draw as dots at all
/// (0 to 1): few edges are read one by one however close they lie, and a
/// tree's crowd is only at its hubs, where the nodes say it.
pub fn worth(n: usize, m: usize) -> f32 {
    let ramp = |v: f32, (from, to): (f32, f32)| ((v - from) / (to - from)).clamp(0.0, 1.0);
    let many = ramp(m as f32, FEW_EDGES);
    if m >= MANY_EDGES {
        return many;
    }
    many * ramp(m as f32 / n.max(1) as f32, TREE_LIKE)
}

/// The length of edge in a unit of area where the drawing is crowded (its
/// 97th percentile), from a sample of `edges`: `(source, target)` for an
/// index under `m`. A few microseconds, at any size.
pub fn density(x: &[f32], y: &[f32], m: usize, edge: impl Fn(usize) -> (u32, u32)) -> f32 {
    let stride = m.div_ceil(SAMPLE).max(1);
    let ends: Vec<[f32; 4]> = (0..m)
        .step_by(stride)
        .map(|e| {
            let (a, b) = edge(e);
            let (a, b) = (a as usize, b as usize);
            [x[a], y[a], x[b], y[b]]
        })
        .filter(|e| e.iter().all(|v| v.is_finite()))
        .collect();
    if ends.is_empty() {
        return 0.0;
    }
    // The middle of the drawing: a few far nodes do not say how large it is.
    let middle = |at: usize| {
        let mut v: Vec<f32> = ends.iter().flat_map(|e| [e[at], e[at + 2]]).collect();
        v.sort_unstable_by(f32::total_cmp);
        let q = |q: f32| v[((v.len() - 1) as f32 * q) as usize];
        (q(0.02), q(0.98))
    };
    let ((x0, x1), (y0, y1)) = (middle(0), middle(1));
    let bin = (x1 - x0).max(y1 - y0) / BINS as f32;
    if bin.is_nan() || bin <= 0.0 {
        return 0.0;
    }
    let mut length = vec![0f32; BINS * BINS];
    for [ax, ay, bx, by] in &ends {
        let long = (bx - ax).hypot(by - ay);
        let steps = ((2.0 * long / bin).ceil() as usize).clamp(1, 8 * BINS);
        for s in 0..steps {
            let t = (s as f32 + 0.5) / steps as f32;
            let (i, j) = (
                (ax + (bx - ax) * t - x0) / bin,
                (ay + (by - ay) * t - y0) / bin,
            );
            if i >= 0.0 && j >= 0.0 && i < BINS as f32 && j < BINS as f32 {
                length[j as usize * BINS + i as usize] += long / steps as f32;
            }
        }
    }
    length.retain(|&l| l > 0.0);
    if length.is_empty() {
        return 0.0;
    }
    length.sort_unstable_by(f32::total_cmp);
    let crowded = length[((length.len() - 1) as f32 * 0.97) as usize];
    crowded * (m as f32 / ends.len() as f32) / (bin * bin)
}

/// The nodes that stand over the field, largest first: of `order` (every
/// node, largest first) those in view, each clear of the ones before it.
/// None where no node is larger than the rest: then none is worth naming.
pub fn landmarks(
    order: &[u32],
    radius: &[f32],
    shown: impl Fn(usize) -> bool,
    camera: &Camera,
    ratio: f32,
    at: impl Fn(usize) -> (f32, f32),
) -> Vec<u32> {
    let mut found: Vec<(u32, f32, f32, f32)> = Vec::new();
    let Some(&middle) = order.get(order.len() / 2) else {
        return Vec::new();
    };
    let least = (1.25 * radius[middle as usize]).max(1.8 * ratio);
    let (w, h) = camera.viewport;
    let mut seen = 0;
    for &i in order {
        let r = radius[i as usize];
        if r < least || seen >= CANDIDATES || found.len() >= MOST_LANDMARKS {
            break;
        }
        let (x, y) = at(i as usize);
        let (px, py) = camera.to_pixel(x, y);
        if !(px > -r && py > -r && px < w + r && py < h + r) || !shown(i as usize) {
            continue;
        }
        seen += 1;
        let clear = found.iter().all(|&(_, ox, oy, or)| {
            let room = r + or + LANDMARK_GAP * ratio;
            (ox - px).powi(2) + (oy - py).powi(2) >= room * room
        });
        if clear {
            found.push((i, px, py, r));
        }
    }
    found.into_iter().map(|(i, ..)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(center: (f32, f32), pixels_per_unit: f32) -> Camera {
        Camera {
            center,
            pixels_per_unit,
            viewport: (1000.0, 700.0),
        }
    }

    #[test]
    fn a_small_graph_and_a_tree_are_lines() {
        assert_eq!(worth(500, 1000), 0.0);
        assert_eq!(worth(5000, 4999), 0.0);
        assert_eq!(worth(350, 14_000), 1.0);
        assert_eq!(worth(46_318, 1_000_000), 1.0);
        assert!((0.3..0.7).contains(&worth(300, 2500)));
    }

    #[test]
    fn a_cell_keeps_its_size_on_screen_within_a_doubling() {
        for zoom in [1e-4, 0.03, 0.9, 1.0, 1.7, 450.0] {
            for ratio in [1.0, 2.0] {
                let l = Lattice::of(&camera((3.0, -8.0), zoom), ratio);
                let px = l.cell * f64::from(zoom);
                let least = f64::from(CELL_PX * ratio);
                assert!(px >= least * 0.9999 && px < 2.0001 * least, "{zoom}: {px}");
            }
        }
    }

    #[test]
    fn the_lattice_is_the_worlds() {
        // A pan and a small zoom see other cells of one lattice.
        let a = Lattice::of(&camera((10.0, 4.0), 2.0), 1.0);
        let b = Lattice::of(&camera((17.3, -6.1), 2.1), 1.0);
        assert_eq!(a.cell, b.cell);
        for (p, q) in [(a.origin.0, b.origin.0), (a.origin.1, b.origin.1)] {
            assert_eq!(((p - q) / a.cell).fract(), 0.0);
        }
    }

    #[test]
    fn a_lattice_covers_its_own_camera_and_what_is_inside_it() {
        for zoom in [0.031, 1.0, 1.9, 77.0] {
            let c = camera((5.0, 5.0), zoom);
            let l = Lattice::of(&c, 1.0);
            assert!(l.covers(&c), "{zoom}");
            assert!(l.covers(&camera((5.0, 5.0), 2.0 * zoom)));
            assert!(!l.covers(&camera((5.0, 5.0), 0.4 * zoom)));
            assert!(!l.covers(&camera((5.0 + 600.0 / zoom, 5.0), zoom)));
        }
    }

    #[test]
    fn a_crowd_is_dots_and_a_few_edges_are_lines() {
        assert_eq!(tone(0.0, 1.0).dots, 0.0);
        assert_eq!(tone(f32::NAN, 1.0).dots, 0.0);
        assert_eq!(tone(2.0, 1.0).dots, 0.0);
        assert_eq!(tone(100.0, 1.0).dots, 1.0);
        assert_eq!(tone(100.0, 1.0).full, 100.0);
        let mid = tone(0.5 * (LINES_TO + DOTS_FROM), 1.0).dots;
        assert!(mid > 0.0 && mid < 1.0);
    }

    #[test]
    fn density_is_the_length_of_edge_in_a_unit_of_area() {
        // A sheet of 100 by 100 with a horizontal line at every tenth.
        let (mut x, mut y) = (Vec::new(), Vec::new());
        for i in 0..1000 {
            x.extend([0.0, 100.0]);
            y.extend([i as f32 * 0.1; 2]);
        }
        let d = density(&x, &y, 1000, |e| (2 * e as u32, 2 * e as u32 + 1));
        assert!((8.0..13.0).contains(&d), "{d}");
        // Sampled or not, much the same.
        let (big_x, big_y) = (x.repeat(8), y.repeat(8));
        let e = density(&big_x, &big_y, 8000, |e| (2 * e as u32, 2 * e as u32 + 1));
        assert!((e / d / 8.0 - 1.0).abs() < 0.3, "{e} {d}");
        assert_eq!(density(&[], &[], 0, |_| (0, 0)), 0.0);
        assert_eq!(density(&[1.0], &[1.0], 5, |_| (0, 0)), 0.0);
    }

    #[test]
    fn landmarks_are_the_large_nodes_clear_of_one_another() {
        let c = camera((0.0, 0.0), 1.0);
        let radius = [8.0, 7.0, 6.0, 5.0, 1.5, 1.5, 1.5, 1.5, 1.5];
        let at = [
            (0.0, 0.0),
            (4.0, 0.0),
            (100.0, 0.0),
            (9000.0, 0.0),
            (-50.0, 0.0),
            (-60.0, 0.0),
            (-70.0, 0.0),
            (-80.0, 0.0),
            (-90.0, 0.0),
        ];
        let order: Vec<u32> = (0..9).collect();
        // 1 is on 0, 3 is out of view, and the rest are like most.
        assert_eq!(
            landmarks(&order, &radius, |_| true, &c, 1.0, |i| at[i]),
            [0, 2]
        );
        assert_eq!(
            landmarks(&order, &radius, |i| i != 0, &c, 1.0, |i| at[i]),
            [1, 2]
        );
        // Nodes all of one size: none stands out.
        assert!(landmarks(&order, &[8.0; 9], |_| true, &c, 1.0, |i| at[i]).is_empty());
        assert!(landmarks(&[], &[], |_| true, &c, 1.0, |_| (0.0, 0.0)).is_empty());
    }
}
