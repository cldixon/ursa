//! A proposal's preview (paired mode): what a delta would do to the graph
//! drawn, as ghosts over it, with nothing written to the result.
//!
//! A proposal is a graph step not yet applied (an `.expand 33` the agent
//! suggests). Its delta, the UGR [`GraphDelta`] that `graph.explore` would
//! return, is read here against the result drawn, and gives:
//!
//! - **coming**: the nodes it would add, and the removed nodes it would
//!   show again. A new node is placed by the rule a delta's new nodes
//!   start from when it is applied ([`crate::live::place_beside`]): where
//!   the delta puts it, else beside the node a new edge joins it to, on a
//!   golden-angle spiral, else around the middle of the drawing. The
//!   layout would then move it; a preview never runs one.
//! - **coming edges**: the edges it would add, and the removed edges it
//!   would show again, by their ends.
//! - **going**: the shown nodes it would remove.
//! - how many shown edges it would remove: counted, not drawn (a going
//!   node's edges go with it).
//!
//! Nothing here touches the GPU: [`crate::view::View::set_ghost`] turns a
//! [`Ghost`] into instances for the renderer, again whenever the positions
//! change, so the ghosts follow the nodes they hang from.

use crate::model::{GraphDelta, GraphResult, ModelError, Op};

/// What a delta would add and take away, against one result.
#[derive(Debug, Clone, PartialEq)]
pub struct Ghost {
    /// The result's node slots when it was read: a new node's index is
    /// `n0 + i`.
    n0: usize,
    /// Each new node's position where the delta gives one, else `NaN`.
    new_x: Vec<f32>,
    new_y: Vec<f32>,
    /// Removed nodes it would show again.
    restored: Vec<u32>,
    /// The new edges, `src, dst` by node index (new nodes from `n0`).
    added: Vec<u32>,
    /// Removed edges it would show again, `src, dst`.
    restored_edges: Vec<u32>,
    /// Shown nodes it would remove.
    going: Vec<u32>,
    /// How many shown edges it would remove.
    going_edges: usize,
}

/// How much a preview shows ([`Ghost::counts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostCounts {
    /// Nodes that would appear: new, or shown again.
    pub nodes: usize,
    /// Edges that would appear.
    pub edges: usize,
    /// Shown nodes that would go.
    pub removed_nodes: usize,
    /// Shown edges that would go (not drawn).
    pub removed_edges: usize,
}

/// A ghost node as the renderer draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GhostNode {
    pub x: f32,
    pub y: f32,
    /// In pixels, before the view's shrinking.
    pub radius: f32,
    /// It would go, rather than come.
    pub going: bool,
}

fn bad(text: String) -> ModelError {
    ModelError(text)
}

impl Ghost {
    /// Read `delta` against `result`, the result drawn. Nothing is applied.
    ///
    /// Every index the delta names is checked against the slots there would
    /// be; the rest of what [`GraphResult::apply`] checks is not, so a
    /// delta that passes here can still be refused when applied.
    pub fn plan(result: &GraphResult, delta: &GraphDelta) -> Result<Ghost, ModelError> {
        let (n0, m0) = (result.n_nodes(), result.n_edges());
        let mut g = Ghost {
            n0,
            new_x: Vec::new(),
            new_y: Vec::new(),
            restored: Vec::new(),
            added: Vec::new(),
            restored_edges: Vec::new(),
            going: Vec::new(),
            going_edges: 0,
        };
        // The slots as the ops change them.
        let (mut n, mut m) = (n0, m0);
        for op in &delta.ops {
            match op {
                Op::AddNodes(batch) => {
                    let k = batch.len();
                    match &batch.positions {
                        Some(p) if p.x.len() == k && p.y.len() == k => {
                            g.new_x.extend_from_slice(&p.x);
                            g.new_y.extend_from_slice(&p.y);
                        }
                        _ => {
                            g.new_x.resize(g.new_x.len() + k, f32::NAN);
                            g.new_y.resize(g.new_y.len() + k, f32::NAN);
                        }
                    }
                    n += k;
                }
                Op::PopNodes(batch) => {
                    let k = batch.len();
                    if k > n {
                        return Err(bad(format!("a delta pops {k} of {n} nodes")));
                    }
                    n -= k;
                    // New ones go again; old ones would go.
                    g.new_x.truncate(n.saturating_sub(n0));
                    g.new_y.truncate(n.saturating_sub(n0));
                    for v in n..n0 {
                        g.go(result, v as u32);
                    }
                    let gone = |v: u32| v as usize >= n;
                    let kept: Vec<u32> = g
                        .added
                        .chunks_exact(2)
                        .filter(|e| !gone(e[0]) && !gone(e[1]))
                        .flatten()
                        .copied()
                        .collect();
                    g.added = kept;
                }
                Op::AddEdges(batch) => {
                    if batch.src.len() != batch.dst.len() {
                        return Err(bad("an edge batch's src and dst differ in length".into()));
                    }
                    for (&s, &d) in batch.src.iter().zip(&batch.dst) {
                        if s as usize >= n || d as usize >= n {
                            return Err(bad(format!(
                                "an edge {s}-{d} names a node past the {n} there would be"
                            )));
                        }
                        g.added.extend([s, d]);
                    }
                    m += batch.len();
                }
                Op::PopEdges(batch) => {
                    let k = batch.len();
                    if k > m {
                        return Err(bad(format!("a delta pops {k} of {m} edges")));
                    }
                    // The new edges first, then shown ones would go.
                    let new = (m - m0.min(m)).min(k);
                    g.added.truncate(g.added.len().saturating_sub(2 * new));
                    let old = k - new;
                    let first = m - k;
                    g.going_edges += (first..first + old)
                        .filter(|&e| e < m0 && result.edge_is_shown(e))
                        .count();
                    m -= k;
                }
                Op::RemoveNodes(nodes) => {
                    for &v in nodes {
                        if v as usize >= n {
                            return Err(bad(format!(
                                "node {v} is not one of the {n} there would be"
                            )));
                        }
                        g.restored.retain(|&r| r != v);
                        g.go(result, v);
                    }
                }
                Op::RestoreNodes(nodes) => {
                    for &v in nodes {
                        if v as usize >= n {
                            return Err(bad(format!(
                                "node {v} is not one of the {n} there would be"
                            )));
                        }
                        g.going.retain(|&r| r != v);
                        if (v as usize) < n0 && result.node_is_removed(v as usize) {
                            g.restored.push(v);
                        }
                    }
                }
                Op::RemoveEdges(edges) => {
                    for &e in edges {
                        if e as usize >= m {
                            return Err(bad(format!(
                                "edge {e} is not one of the {m} there would be"
                            )));
                        }
                        if (e as usize) < m0 && result.edge_is_shown(e as usize) {
                            g.going_edges += 1;
                        }
                    }
                }
                Op::RestoreEdges(edges) => {
                    for &e in edges {
                        let e = e as usize;
                        if e >= m {
                            return Err(bad(format!(
                                "edge {e} is not one of the {m} there would be"
                            )));
                        }
                        if e < m0 && result.edge_is_removed(e) {
                            g.restored_edges.extend([result.src()[e], result.dst()[e]]);
                        }
                    }
                }
                // Labels, columns, highlights, encodings and positions:
                // nothing a ghost shows.
                _ => {}
            }
        }
        g.restored.sort_unstable();
        g.restored.dedup();
        g.going.sort_unstable();
        g.going.dedup();
        Ok(g)
    }

    /// A shown node of the result would go.
    fn go(&mut self, result: &GraphResult, v: u32) {
        if (v as usize) < self.n0 && !result.node_is_removed(v as usize) {
            self.going.push(v);
        }
    }

    /// The result's node slots it was read against.
    pub fn n0(&self) -> usize {
        self.n0
    }

    /// How much it shows: nodes and edges that would appear, and that
    /// would go.
    pub fn counts(&self) -> GhostCounts {
        GhostCounts {
            nodes: self.new_x.len() + self.restored.len(),
            edges: (self.added.len() + self.restored_edges.len()) / 2,
            removed_nodes: self.going.len(),
            removed_edges: self.going_edges,
        }
    }

    /// The shown nodes it would remove.
    pub fn going(&self) -> &[u32] {
        &self.going
    }

    /// The ghosts to draw over the result's nodes at `x`, `y` (one per
    /// slot, `n0` of them) with radii `radius`: the nodes, coming then
    /// going, and the edges, each `[x, y, x, y]`. `hidden(v)` says whether
    /// an old node is hidden now; an edge at a hidden node the delta does
    /// not show again is not drawn.
    pub fn instances(
        &self,
        x: &[f32],
        y: &[f32],
        radius: &[f32],
        hidden: impl Fn(u32) -> bool,
    ) -> (Vec<GhostNode>, Vec<[f32; 4]>) {
        let n0 = self.n0;
        debug_assert_eq!(x.len(), n0);
        let (mut nx, mut ny) = (self.new_x.clone(), self.new_y.clone());
        crate::live::place_beside(
            x,
            y,
            &mut nx,
            &mut ny,
            &evens(&self.added),
            &odds(&self.added),
        );
        // A new node's size: the drawing's mean, of a few thousand nodes
        // evenly taken (the page sizes it once it is applied).
        let stride = n0.div_ceil(4096).max(1);
        let sample: Vec<f32> = radius.iter().step_by(stride).copied().collect();
        let mean = match sample.len() {
            0 => 4.0,
            k => sample.iter().sum::<f32>() / k as f32,
        };
        let mut nodes = Vec::with_capacity(nx.len() + self.restored.len() + self.going.len());
        for (&x, &y) in nx.iter().zip(&ny) {
            nodes.push(GhostNode {
                x,
                y,
                radius: mean,
                going: false,
            });
        }
        for &v in self.restored.iter().chain(&self.going) {
            let v = v as usize;
            nodes.push(GhostNode {
                x: x[v],
                y: y[v],
                radius: radius[v],
                going: self.going.binary_search(&(v as u32)).is_ok(),
            });
        }
        let at = |v: u32| -> (f32, f32) {
            let v = v as usize;
            if v < n0 {
                (x[v], y[v])
            } else {
                (nx[v - n0], ny[v - n0])
            }
        };
        let shown =
            |v: u32| v as usize >= n0 || !hidden(v) || self.restored.binary_search(&v).is_ok();
        let edges = self
            .added
            .chunks_exact(2)
            .chain(self.restored_edges.chunks_exact(2))
            .filter(|e| shown(e[0]) && shown(e[1]))
            .map(|e| {
                let (a, b) = (at(e[0]), at(e[1]));
                [a.0, a.1, b.0, b.1]
            })
            .collect();
        (nodes, edges)
    }
}

fn evens(pairs: &[u32]) -> Vec<u32> {
    pairs.iter().step_by(2).copied().collect()
}

fn odds(pairs: &[u32]) -> Vec<u32> {
    pairs.iter().skip(1).step_by(2).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::LiveResult;
    use crate::model::*;
    use crate::scene::Theme;

    /// A star: node 0 joined to 1, 2 and 3.
    fn star() -> GraphResult {
        GraphResult::build(
            None,
            Provenance::default(),
            &GraphDelta::new(vec![
                Op::AddNodeLabel(NodeLabel::new("n", KeyType::Int)),
                Op::AddEdgeLabel("e".into()),
                Op::AddNodes(NodeBatch::of_label(0, [0i64, 1, 2, 3])),
                Op::AddEdges(EdgeBatch::of_label(0, vec![0, 0, 0], vec![1, 2, 3])),
            ]),
        )
        .unwrap()
    }

    /// `.expand 1`'s delta: two new nodes, 4 and 5, joined to node 1.
    fn expand_one() -> GraphDelta {
        GraphDelta::new(vec![
            Op::AddNodes(NodeBatch::of_label(0, [10i64, 11])),
            Op::AddEdges(EdgeBatch::of_label(0, vec![1, 1], vec![4, 5])),
        ])
    }

    const X: [f32; 4] = [0.0, 10.0, -10.0, 0.0];
    const Y: [f32; 4] = [0.0, 0.0, 0.0, 10.0];

    #[test]
    fn a_preview_places_new_nodes_where_applying_would_start_them() {
        let result = star();
        let delta = expand_one();
        let ghost = Ghost::plan(&result, &delta).unwrap();
        assert_eq!(
            ghost.counts(),
            GhostCounts {
                nodes: 2,
                edges: 2,
                removed_nodes: 0,
                removed_edges: 0
            }
        );
        let radius = [4.0; 4];
        let (nodes, edges) = ghost.instances(&X, &Y, &radius, |_| false);
        assert_eq!(nodes.len(), 2);
        assert_eq!(edges.len(), 2);
        assert!(nodes.iter().all(|n| !n.going && n.radius == 4.0));

        // Applied, the view starts the new nodes at the same places.
        let theme = Theme::light();
        let (mut live, mut drawn) = LiveResult::new(result.clone(), &theme);
        drawn.x = X.to_vec();
        drawn.y = Y.to_vec();
        live.apply(&delta, &mut drawn.parts(&theme)).unwrap();
        let (x, y) = (&drawn.x, &drawn.y);
        for (i, node) in nodes.iter().enumerate() {
            assert_eq!((node.x, node.y), (x[4 + i], y[4 + i]));
        }
        // Each edge runs from node 1 to its new node.
        for (edge, node) in edges.iter().zip(&nodes) {
            assert_eq!(*edge, [10.0, 0.0, node.x, node.y]);
        }
        // Beside node 1, not at the middle.
        assert!(nodes.iter().all(|n| (n.x - 10.0).hypot(n.y) < 10.0));
    }

    #[test]
    fn a_preview_shows_what_goes_and_what_comes_back() {
        let mut result = star();
        // Node 3 is hidden, and so is the edge 0-2.
        result
            .apply(&GraphDelta::new(vec![
                Op::RemoveNodes(vec![3]),
                Op::RemoveEdges(vec![1]),
            ]))
            .unwrap();
        // `.hide 1` and `.show 3`, with the edge 0-2 back.
        let delta = GraphDelta::new(vec![
            Op::RemoveNodes(vec![1]),
            Op::RestoreNodes(vec![3]),
            Op::RestoreEdges(vec![1]),
        ]);
        let ghost = Ghost::plan(&result, &delta).unwrap();
        assert_eq!(
            ghost.counts(),
            GhostCounts {
                nodes: 1,
                edges: 1,
                removed_nodes: 1,
                removed_edges: 0
            }
        );
        assert_eq!(ghost.going(), [1]);
        let (nodes, edges) = ghost.instances(&X, &Y, &[3.0, 5.0, 6.0, 7.0], |v| v == 3);
        assert_eq!(
            nodes,
            [
                GhostNode {
                    x: 0.0,
                    y: 10.0,
                    radius: 7.0,
                    going: false
                },
                GhostNode {
                    x: 10.0,
                    y: 0.0,
                    radius: 5.0,
                    going: true
                },
            ]
        );
        assert_eq!(edges, [[0.0, 0.0, -10.0, 0.0]]);

        // A shown edge removed is counted; hiding a hidden node is nothing.
        let delta = GraphDelta::new(vec![Op::RemoveEdges(vec![0, 1]), Op::RemoveNodes(vec![3])]);
        let counts = Ghost::plan(&result, &delta).unwrap().counts();
        assert_eq!((counts.removed_edges, counts.removed_nodes), (1, 0));
    }

    #[test]
    fn a_preview_of_a_delta_that_does_not_fit_is_refused() {
        let result = star();
        for delta in [
            GraphDelta::new(vec![Op::AddEdges(EdgeBatch::of_label(0, vec![0], vec![4]))]),
            GraphDelta::new(vec![Op::RemoveNodes(vec![9])]),
            GraphDelta::new(vec![Op::RestoreEdges(vec![3])]),
        ] {
            assert!(Ghost::plan(&result, &delta).is_err(), "{delta:?}");
        }
        // Nothing was written to the result.
        assert_eq!(result, star());
    }

    #[test]
    fn an_undo_previewed_shows_its_popped_nodes_going() {
        let mut result = star();
        let delta = expand_one();
        result.apply(&delta).unwrap();
        let ghost = Ghost::plan(&result, &delta.invert()).unwrap();
        assert_eq!(ghost.going(), [4, 5]);
        assert_eq!(ghost.counts().removed_edges, 2);
        assert_eq!(ghost.counts().nodes, 0);
    }
}
