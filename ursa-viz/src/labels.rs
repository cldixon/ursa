//! Which nodes carry a label, and where it goes (URSA-26). No GPU: the front
//! end draws the text, and measures it.
//!
//! [`choose`] takes the nodes in view in order of priority and gives each a
//! rectangle beside its disc, until a budget of them is placed:
//!
//! 1. the hovered node, then the selected ones;
//! 2. the nodes the last step added;
//! 3. what the drawing is about: a path's nodes, its ends and seeds, another
//!    client's selection, and the pinned nodes;
//! 4. the rest, by their radius as drawn, largest first. A node that had a
//!    label the last time counts as a little larger than it is, so that two
//!    near equals do not take turns as the camera moves.
//!
//! A label tries the right of its disc, then the left, then above and below:
//! first a place clear of every other label and of the larger discs, and
//! then one clear of the labels and of any disc as large as its own. With
//! neither it is left out, so labels never overlap. Labels keep inside the
//! canvas, less what a panel covers.
//!
//! The cost is a pass over the nodes in view, a partial sort, and at most
//! [`TRIES`] times the budget of nodes tried; only those are measured.

use std::cmp::Ordering;

use crate::highlight::flag;
use crate::spatial::Discs;

/// How many nodes are tried for each label of the budget: past that the
/// canvas is as full as it gets, and the rest are smaller still.
pub const TRIES: usize = 6;
/// How many of the largest discs in view a label keeps clear of.
const OBSTACLES: usize = 1500;
/// A disc smaller than this, in pixels of radius, is no obstacle.
const LEAST_OBSTACLE: f32 = 2.5;
/// How much larger a node that had a label counts.
const KEEP: f32 = 1.2;

/// What a front end asks of [`choose`], in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ask {
    /// The most labels to place.
    pub budget: usize,
    /// A label's height.
    pub height: f32,
    /// The space between a disc and its label, and between two labels.
    pub gap: f32,
    /// What is covered at the left, top, right and bottom of the canvas.
    pub inset: [f32; 4],
}

/// A label to draw: its node, and its rectangle's top left and width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub node: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

/// `[x0, y0, x1, y1]`, in pixels.
type Rect = [f32; 4];

/// Rectangles in the cells they cover, to find the ones that meet another.
struct Cells {
    size: f32,
    columns: usize,
    rows: usize,
    cells: Vec<Vec<u32>>,
    /// Each rectangle, and the radius of the disc it is around (infinite
    /// for a label's).
    held: Vec<(Rect, f32, u32)>,
}

impl Cells {
    fn new(width: f32, height: f32, size: f32) -> Self {
        let size = size.max(8.0);
        let across = |side: f32| ((side / size).ceil().max(1.0) as usize).min(512);
        let (columns, rows) = (across(width), across(height));
        Self {
            size,
            columns,
            rows,
            cells: vec![Vec::new(); columns * rows],
            held: Vec::new(),
        }
    }

    fn covered(&self, r: &Rect) -> impl Iterator<Item = usize> + '_ {
        // `as` clamps what is off the canvas to its first cells.
        let at = |v: f32, n: usize| ((v / self.size) as usize).min(n - 1);
        let (x0, x1) = (at(r[0], self.columns), at(r[2], self.columns));
        let (y0, y1) = (at(r[1], self.rows), at(r[3], self.rows));
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| y * self.columns + x))
    }

    fn add(&mut self, r: Rect, radius: f32, node: u32) {
        let at = self.held.len() as u32;
        self.held.push((r, radius, node));
        for cell in self.covered(&r).collect::<Vec<_>>() {
            self.cells[cell].push(at);
        }
    }

    /// Whether `r` meets a label, or a disc of at least `radius` that is not
    /// `node`'s own.
    fn taken(&self, r: &Rect, radius: f32, node: u32) -> bool {
        self.covered(r).any(|cell| {
            self.cells[cell].iter().any(|&i| {
                let (b, of, whose) = &self.held[i as usize];
                *of >= radius
                    && !(of.is_finite() && *whose == node)
                    && r[0] < b[2]
                    && b[0] < r[2]
                    && r[1] < b[3]
                    && b[1] < r[3]
            })
        })
    }
}

/// The tier of the nodes the last step added ([`tier`]).
const NEW: u8 = 2;
/// And of a node with nothing to say but its size.
pub(crate) const PLAIN: u8 = 4;

/// How early a node of these flags is placed, `fresh` if it is new.
pub(crate) fn tier(flags: u8, fresh: bool) -> u8 {
    const ABOUT: u8 = flag::HIGHLIGHTED | flag::SEED | flag::OTHER | flag::PINNED;
    if flags & flag::HOVERED != 0 {
        0
    } else if flags & flag::SELECTED != 0 {
        1
    } else if fresh {
        NEW
    } else if flags & ABOUT != 0 {
        3
    } else {
        PLAIN
    }
}

struct Candidate {
    node: u32,
    x: f32,
    y: f32,
    /// How far from its centre its disc reaches, or its ring if it has one
    /// to keep clear of.
    radius: f32,
    tier: u8,
    /// What it is ranked by within its tier.
    size: f32,
}

/// The labels of `nodes` (those that may be in view, each once), in the
/// order they were placed. `shown` says whether a node had a label the last
/// time, `ring` how far from its centre a node's ring reaches if its label
/// is to start outside one, in pixels, and whether it is new, and `width` how wide its text is, or 0 for one with nothing to say.
pub fn choose(
    discs: &Discs<'_>,
    nodes: impl Iterator<Item = u32>,
    ask: &Ask,
    shown: impl Fn(u32) -> bool,
    ring: impl Fn(u32, f32) -> (f32, bool),
    mut width: impl FnMut(u32) -> f32,
) -> Vec<Placed> {
    let (w, h) = discs.camera.viewport;
    let [left, top, right, bottom] = ask.inset;
    let area = [left, top, w - right, h - bottom];
    let mut found: Vec<Candidate> = nodes
        .filter_map(|node| {
            let i = node as usize;
            let flags = discs.flags[i];
            if flags & flag::HIDDEN != 0 {
                return None;
            }
            let (x, y) = discs.camera.to_pixel(discs.x[i], discs.y[i]);
            // Not a number is not inside.
            let inside = x >= area[0] && x <= area[2] && y >= area[1] && y <= area[3];
            if !inside {
                return None;
            }
            let drawn = discs.drawn_radius(i);
            let (ring, fresh) = ring(node, drawn);
            Some(Candidate {
                node,
                x,
                y,
                radius: drawn.max(ring),
                tier: tier(flags, fresh),
                size: drawn * if shown(node) { KEEP } else { 1.0 },
            })
        })
        .collect();
    let first = |a: &Candidate, b: &Candidate| -> Ordering {
        (a.tier.cmp(&b.tier))
            .then(b.size.total_cmp(&a.size))
            .then(a.node.cmp(&b.node))
    };
    // Only the first are needed in order.
    let most = OBSTACLES.max(TRIES * ask.budget);
    if found.len() > most {
        found.select_nth_unstable_by(most, first);
        found.truncate(most);
    }
    found.sort_unstable_by(first);

    let mut cells = Cells::new(w, h, 2.0 * ask.height);
    let obstacles = found.iter().take(OBSTACLES);
    for c in obstacles.filter(|c| c.radius >= LEAST_OBSTACLE) {
        let r = c.radius;
        // A new node's ring is what the step is seen by: only what was
        // pointed at is named over one.
        let weight = if c.tier == NEW { f32::MAX } else { r };
        cells.add([c.x - r, c.y - r, c.x + r, c.y + r], weight, c.node);
    }
    let mut placed = Vec::new();
    for c in found.iter().take(TRIES * ask.budget) {
        if placed.len() >= ask.budget {
            break;
        }
        let wide = width(c.node);
        // Nothing to say, or not a number.
        if wide.is_nan() || wide <= 0.0 {
            continue;
        }
        let off = c.radius + ask.gap;
        let (half_w, half_h) = (0.5 * wide, 0.5 * ask.height);
        let places = [
            (c.x + off, c.y - half_h),
            (c.x - off - wide, c.y - half_h),
            (c.x - half_w, c.y - off - ask.height),
            (c.x - half_w, c.y + off),
        ];
        let fits = |radius: f32| {
            places.iter().copied().find(|&(x, y)| {
                let r = [x, y, x + wide, y + ask.height];
                let inside =
                    r[0] >= area[0] && r[1] >= area[1] && r[2] <= area[2] && r[3] <= area[3];
                inside && !cells.taken(&r, radius, c.node)
            })
        };
        // Clear of every disc there is, or else of those as large; what was
        // pointed at, or is new, of the other labels alone.
        let last = match c.tier {
            NEW => f32::MAX,
            tier if tier < NEW => f32::INFINITY,
            _ => c.radius,
        };
        let Some((x, y)) = fits(0.0).or_else(|| fits(last)) else {
            continue;
        };
        let pad = 0.5 * ask.gap;
        cells.add(
            [x - pad, y, x + wide + pad, y + ask.height],
            f32::INFINITY,
            c.node,
        );
        placed.push(Placed {
            node: c.node,
            x,
            y,
            width: wide,
        });
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Camera;

    const ASK: Ask = Ask {
        budget: 300,
        height: 14.0,
        gap: 4.0,
        inset: [0.0; 4],
    };

    struct Scene {
        x: Vec<f32>,
        y: Vec<f32>,
        radius: Vec<f32>,
        flags: Vec<u8>,
        camera: Camera,
    }

    impl Scene {
        /// `n` nodes scattered over a 1000 x 700 canvas, at the pixels
        /// their positions say but for the middle.
        fn scattered(n: usize) -> Self {
            let mut seed = 7u64;
            let mut next = move || {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (seed >> 40) as f32 / (1u64 << 24) as f32
            };
            let mut s = Scene {
                x: Vec::new(),
                y: Vec::new(),
                radius: Vec::new(),
                flags: vec![0; n],
                camera: Camera {
                    center: (0.0, 0.0),
                    pixels_per_unit: 1.0,
                    viewport: (1000.0, 700.0),
                },
            };
            for _ in 0..n {
                s.x.push(1000.0 * next() - 500.0);
                s.y.push(700.0 * next() - 350.0);
                s.radius.push(2.0 + 6.0 * next().powi(4));
            }
            s
        }

        fn choose(&self, ask: &Ask, shown: &[u32]) -> Vec<Placed> {
            self.choose_with(ask, shown, &[])
        }

        fn choose_with(&self, ask: &Ask, shown: &[u32], fresh: &[u32]) -> Vec<Placed> {
            let discs = Discs {
                x: &self.x,
                y: &self.y,
                radius: &self.radius,
                flags: &self.flags,
                camera: &self.camera,
                scale: 1.0,
            };
            let n = self.x.len() as u32;
            choose(
                &discs,
                0..n,
                ask,
                |v| shown.contains(&v),
                |v, r| match fresh.contains(&v) {
                    true => (r + 8.0, true),
                    false => (0.0, false),
                },
                |v| 20.0 + (v % 50) as f32,
            )
        }
    }

    fn apart(placed: &[Placed], height: f32) -> bool {
        placed.iter().enumerate().all(|(i, a)| {
            placed[..i].iter().all(|b| {
                a.x >= b.x + b.width
                    || b.x >= a.x + a.width
                    || a.y >= b.y + height
                    || b.y >= a.y + height
            })
        })
    }

    #[test]
    fn labels_do_not_overlap_and_keep_to_the_budget_and_the_canvas() {
        for n in [1, 34, 500, 5000] {
            let s = Scene::scattered(n);
            let placed = s.choose(&ASK, &[]);
            assert!(!placed.is_empty() && placed.len() <= 300.min(n), "{n}");
            assert!(apart(&placed, ASK.height), "{n}");
            assert!(placed.iter().all(|p| {
                p.x >= 0.0 && p.y >= 0.0 && p.x + p.width <= 1000.0 && p.y + 14.0 <= 700.0
            }));
            assert_eq!(placed, s.choose(&ASK, &[]), "the same every time");
            let few = s.choose(&Ask { budget: 5, ..ASK }, &[]);
            assert_eq!(few[..], placed[..few.len()], "the same first ones");
            assert!(few.len() <= 5);
        }
    }

    #[test]
    fn the_largest_come_first_and_what_was_pointed_at_before_them() {
        let mut s = Scene::scattered(2000);
        let largest = (0..2000).max_by(|&a, &b| s.radius[a].total_cmp(&s.radius[b]));
        assert_eq!(s.choose(&ASK, &[])[0].node, largest.unwrap() as u32);
        // Small nodes near the middle, so that a label has room on a side.
        let near: Vec<usize> = (0..2000)
            .filter(|&i| s.x[i].abs() < 300.0 && s.y[i].abs() < 200.0 && s.radius[i] < 3.0)
            .take(3)
            .collect();
        s.flags[near[0]] = flag::SEED;
        s.flags[near[1]] = flag::SELECTED;
        s.flags[near[2]] = flag::HOVERED;
        let placed = s.choose(&Ask { budget: 3, ..ASK }, &[]);
        let nodes: Vec<usize> = placed.iter().map(|p| p.node as usize).collect();
        assert_eq!(nodes, [near[2], near[1], near[0]]);
        // What a step added comes between what was pointed at and the rest.
        let small = near[0] as u32 + 1;
        let placed = s.choose_with(&Ask { budget: 3, ..ASK }, &[], &[small]);
        let nodes: Vec<u32> = placed.iter().map(|p| p.node).collect();
        assert_eq!(nodes[..2], [near[2] as u32, near[1] as u32]);
        assert!(nodes[2] == small || nodes[2] == near[0] as u32, "{nodes:?}");
        // Its label starts outside its ring, and no other is over that.
        let placed = s.choose_with(&ASK, &[], &[small]);
        let (x, y) = s.camera.to_pixel(s.x[small as usize], s.y[small as usize]);
        let r = s.radius[small as usize] + 8.0 - 0.01;
        for p in placed.iter().filter(|p| s.flags[p.node as usize] == 0) {
            let clear =
                x + r <= p.x || x - r >= p.x + p.width || y + r <= p.y || y - r >= p.y + ASK.height;
            assert!(clear, "node {}'s label is over the new node's ring", p.node);
        }
        // Hidden, a node has no label, selected or not.
        s.flags[near[1]] |= flag::HIDDEN;
        let placed = s.choose(&ASK, &[]);
        assert!(placed.iter().all(|p| p.node as usize != near[1]));
    }

    #[test]
    fn a_label_keeps_clear_of_its_own_disc_and_of_larger_ones() {
        let s = Scene::scattered(300);
        for p in s.choose(&ASK, &[]) {
            let own = s.radius[p.node as usize];
            for i in 0..300 {
                if s.radius[i] < own || s.radius[i] < LEAST_OBSTACLE {
                    continue;
                }
                let (x, y) = s.camera.to_pixel(s.x[i], s.y[i]);
                let r = s.radius[i] - 0.01;
                let clear = x + r <= p.x
                    || x - r >= p.x + p.width
                    || y + r <= p.y
                    || y - r >= p.y + ASK.height;
                assert!(clear, "node {}'s label is over disc {i}", p.node);
            }
        }
    }

    #[test]
    fn a_label_that_was_there_stays_beside_a_near_equal() {
        let mut s = Scene::scattered(2);
        (s.x, s.y) = (vec![0.0, 6.0], vec![0.0, 0.0]);
        s.radius = vec![5.0, 5.2];
        let one = Ask { budget: 1, ..ASK };
        assert_eq!(s.choose(&one, &[])[0].node, 1);
        assert_eq!(s.choose(&one, &[0])[0].node, 0);
        s.radius[1] = 9.0;
        assert_eq!(s.choose(&one, &[0])[0].node, 1);
    }

    #[test]
    fn nothing_is_placed_under_a_panel_or_for_no_text() {
        let s = Scene::scattered(500);
        let inset = [0.0, 0.0, 400.0, 0.0];
        let placed = s.choose(&Ask { inset, ..ASK }, &[]);
        assert!(!placed.is_empty());
        assert!(placed.iter().all(|p| p.x + p.width <= 600.0));
        let discs = Discs {
            x: &s.x,
            y: &s.y,
            radius: &s.radius,
            flags: &s.flags,
            camera: &s.camera,
            scale: 1.0,
        };
        assert!(choose(
            &discs,
            0..500,
            &ASK,
            |_| false,
            |_, _| (0.0, false),
            |_| 0.0
        )
        .is_empty());
        assert!(choose(
            &discs,
            0..500,
            &ASK,
            |_| false,
            |_, _| (0.0, false),
            |_| f32::NAN
        )
        .is_empty());
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "a timing: run it in a release build")]
    fn labels_of_131k_nodes_take_5_ms() {
        let s = Scene::scattered(131_072);
        let mut best = f64::INFINITY;
        for _ in 0..10 {
            let start = std::time::Instant::now();
            assert!(!s.choose(&ASK, &[]).is_empty());
            best = best.min(start.elapsed().as_secs_f64() * 1e3);
        }
        println!("labels of 131,072 nodes: {best:.2} ms");
        assert!(best < 5.0, "{best} ms");
    }
}
