//! A layout drawn within reach of its middle.
//!
//! ForceAtlas2 puts a few loosely tied nodes many times as far out as the
//! rest, and a picture that shows them all shows the rest in a corner.
//! [`compact_layout`] keeps every node's direction from the middle, and the
//! order of their distances, and shortens the distances past the radius that
//! holds most of the graph. It uses `+ - * /` and `sqrt` alone, as the layout
//! does, so the same graph is the same drawing on any machine. The graph
//! view draws its live layout so, and `layout_fa2(g, compact => true)`
//! returns the same positions.

/// The share of the mass that stays where it is.
const KEPT: f64 = 0.7;

/// How far past the kept radius the farthest node is drawn, in kept radii.
const REACH: f32 = 1.4;

/// A drawing of fewer nodes is left as it is: its arms are to be read.
const LEAST_NODES: usize = 200;

/// The nodes read to find the middle and the radius.
const SAMPLE: usize = 1 << 14;

/// Draw in what lies far out of positions centered on the origin, as
/// `layout_fa2` returns them. `mass` is each node's weight in finding the
/// middle: its degree + 1.
///
/// Positions as a layout holds them ([`crate::algo::Fa2Multilevel::positions`])
/// are centered first ([`crate::algo::center`]), or their bits are not those
/// `layout_fa2(g, compact => true)` returns.
pub fn compact_layout(x: &mut [f32], y: &mut [f32], mass: &[f32]) {
    let n = x.len();
    if n < LEAST_NODES {
        return;
    }
    let stride = n.div_ceil(SAMPLE);
    let sample = || (0..n).step_by(stride);
    let middle = |v: &[f32]| quantile(sample().map(|i| (v[i], mass[i])).collect(), 0.5);
    let (cx, cy) = (middle(x), middle(y));
    let far = |x: f32, y: f32| ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
    let kept = quantile(sample().map(|i| (far(x[i], y[i]), mass[i])).collect(), KEPT);
    if !(kept > 0.0 && kept.is_finite()) {
        return;
    }
    for (x, y) in x.iter_mut().zip(y) {
        let r = far(*x, *y);
        if r > kept {
            // Level with r at the kept radius, and never past its reach.
            let out = r / kept - 1.0;
            let to = kept * (1.0 + out / (1.0 + out / REACH)) / r;
            *x = cx + (*x - cx) * to;
            *y = cy + (*y - cy) * to;
        }
    }
}

/// The value below which `share` of the weight is.
fn quantile(mut values: Vec<(f32, f32)>, share: f64) -> f32 {
    values.retain(|(v, _)| v.is_finite());
    values.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = values.iter().map(|&(_, w)| f64::from(w)).sum();
    let mut below = 0.0;
    for &(v, w) in &values {
        below += f64::from(w);
        if below >= share * total {
            return v;
        }
    }
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disc of 900 nodes, and an arm of 100 out to 40 times its radius.
    fn with_an_arm() -> (Vec<f32>, Vec<f32>) {
        let disc = (0..900).map(|i| {
            let (r, a) = ((i as f32 / 900.0).sqrt(), i as f32 * 2.399_963);
            (r * a.cos(), r * a.sin())
        });
        disc.chain((1..=100).map(|i| (i as f32 * 0.4, 0.0))).unzip()
    }

    #[test]
    fn an_arm_is_drawn_in_and_the_rest_stays() {
        let (x, y) = with_an_arm();
        let (mut sx, mut sy) = (x.clone(), y.clone());
        compact_layout(&mut sx, &mut sy, &vec![1.0; 1000]);
        let far = sx[999];
        assert!((1.8..2.4).contains(&far), "{far}");
        // The middle of the disc has not moved.
        assert_eq!((sx[0], sy[0]), (x[0], y[0]));
        assert_eq!((sx[300], sy[300]), (x[300], y[300]));
        // And no node of the arm passed another.
        assert!(sx[900..].windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_small_drawing_and_an_even_one_stay_as_they_are() {
        let (mut x, mut y) = (vec![0.0, 1.0, 900.0], vec![0.0; 3]);
        compact_layout(&mut x, &mut y, &[1.0; 3]);
        assert_eq!(x, [0.0, 1.0, 900.0]);
        // A ring: every node at the kept radius.
        let ring = |i: usize| i as f32 * std::f32::consts::TAU / 400.0;
        let (x, y): (Vec<f32>, Vec<f32>) = (0..400).map(|i| (ring(i).cos(), ring(i).sin())).unzip();
        let (mut sx, mut sy) = (x.clone(), y.clone());
        compact_layout(&mut sx, &mut sy, &[1.0; 400]);
        for i in 0..400 {
            assert!((sx[i] - x[i]).abs() < 0.05 && (sy[i] - y[i]).abs() < 0.05);
        }
    }

    #[test]
    fn positions_with_no_extent_stay() {
        let (mut x, mut y) = (vec![3.0; 300], vec![4.0; 300]);
        compact_layout(&mut x, &mut y, &[1.0; 300]);
        assert_eq!((x[299], y[299]), (3.0, 4.0));
    }
}
