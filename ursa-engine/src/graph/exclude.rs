//! Leaving nodes or edges out of the graph for one call (URSA-131):
//! `connected_components(flights, exclude => (SELECT id FROM airports WHERE
//! code = 'DEN'))`.
//!
//! Every catalog function and `algorithms()` takes two more arguments, after
//! the graph:
//!
//! - **`exclude =>`**: node ids, as a traversal's `seeds =>` takes them (a
//!   query of one column, a list or one id). The nodes leave the graph with
//!   every edge at one of them, as NetworkX's `G.remove_nodes_from` removes
//!   them: they have no row in a per-node result, they are not counted by a
//!   statistic, PageRank's teleport or closeness's share of the nodes, and
//!   every other node stays, an isolated one too.
//! - **`exclude_edges =>`**: a query of two columns, the source and
//!   destination ids of each edge to leave out, as `G.remove_edges_from`
//!   takes them: every edge row from the first to the second goes, in the
//!   direction the edge table stores it, and every node stays.
//!
//! Neither builds a second index. The call runs over the graph's own index
//! (cached as any call's): excluded edges are masked out of it through the
//! kernels' [`EdgeMask`], and excluded nodes compact it
//! ([`ursa_core::algo::without_nodes`]), with no ids read or hashed again.
//! Each argument is planned as a child of the graph node and runs when the
//! node runs, as `seeds =>` does.
//!
//! An id from a query that is not a node is skipped, and a notice says how
//! many were; a literal one is an error, as for `seeds =>` (#416).

use datafusion::arrow::array::{Array, ArrayRef};
use datafusion::arrow::compute::{cast_with_options, CastOptions};
use datafusion::error::{DataFusionError, Result};
use ursa_core::algo::without_nodes;
use ursa_core::catalog::{Range, Value};
use ursa_core::topology::EdgeMask;

use super::exec::{first_uncast, not_nodes, sql_text};
use super::id_batches::concat_wide;
use super::index::GraphIndex;
use super::kernels::Exclusion;
use super::node::Excluded;
use super::sides::{Sides, TwoSided};
use super::traversal::{self, TraversalParam, TraversalParamType};
use crate::notices::{NoticeLevel, Notifier};

/// `exclude =>`: the nodes a call leaves out of the graph.
pub const EXCLUDE: TraversalParam = TraversalParam {
    name: "exclude",
    ty: TraversalParamType::Nodes,
    default: Some(Value::Null),
    range: Range::ANY,
    doc: "Node ids to leave out of the graph for this call, with every edge at one of them: \
          a query of one column, a list or one id. NULL leaves none out.",
};

/// `exclude_edges =>`: the edges a call leaves out of the graph.
pub const EXCLUDE_EDGES: TraversalParam = TraversalParam {
    name: "exclude_edges",
    ty: TraversalParamType::Nodes,
    default: Some(Value::Null),
    range: Range::ANY,
    doc: "Edges to leave out of the graph for this call: a query of two columns, source and \
          destination ids; every edge row from the one to the other goes, in its stored \
          direction. NULL leaves none out.",
};

/// The parameters every graph function and traversal takes besides its own.
pub const EXCLUSIONS: &[&TraversalParam] = &[&EXCLUDE, &EXCLUDE_EDGES];

/// The form of an `exclude_edges =>` argument, for messages.
pub const EDGES_QUERY: &str = "(SELECT src, dst FROM ...)";

/// What a traversal leaves out of the graph: its edges are masked out of the
/// index, and with an excluded node every edge at it, so the node is in the
/// index but nothing reaches it, and it starts nothing (`keep` is false for
/// it). A traversal's rows name nodes and edges of the index, so nothing is
/// compacted or mapped back.
#[derive(Debug)]
pub struct Masked {
    /// The edges kept: neither excluded nor at an excluded node.
    pub mask: EdgeMask,
    /// Whether each node is kept; `None` when every node is.
    pub keep: Option<Vec<bool>>,
}

impl Masked {
    /// Whether node `v` is kept.
    pub fn keeps(&self, v: u32) -> bool {
        self.keep.as_ref().is_none_or(|k| k[v as usize])
    }
}

/// What turns a call's excluded ids into an [`Exclusion`] over an index.
pub struct Excluding<'a> {
    pub graph: &'a str,
    pub excluded: &'a Excluded,
    pub notifier: &'a Notifier,
    /// For an edge table between two vertex tables: the index of their keys,
    /// where ids are looked up, and what turns its nodes into those of the
    /// index the call runs on.
    pub two_sided: Option<(&'a GraphIndex, &'a TwoSided, &'a Sides)>,
}

impl Excluding<'_> {
    /// What the call leaves out of `index`: the node ids `nodes` gave (one
    /// column) and the edges `edges` gave (two columns), as drained batches.
    /// `None` when nothing in the graph is left out.
    pub fn exclusion(
        &self,
        index: &GraphIndex,
        nodes: Option<Vec<Vec<ArrayRef>>>,
        edges: Option<Vec<Vec<ArrayRef>>>,
    ) -> Result<Option<Exclusion>> {
        let topo = &index.topology;
        let (keep_nodes, mask) = self.parts(index, nodes, edges)?;
        Ok(match (keep_nodes, mask) {
            (Some(keep), mask) => Some(Exclusion::Nodes(Box::new(without_nodes(
                topo,
                &keep,
                mask.as_ref(),
            )))),
            (None, Some(mask)) if mask.n_kept() < mask.n_edges() => Some(Exclusion::Edges(mask)),
            (None, _) => None,
        })
    }

    /// What a traversal leaves out of `index`: every node stays in the
    /// index, and the excluded ones lose their edges, so no walk reaches
    /// them; the traversal then starts from none of them ([`Masked`]).
    /// `None` when nothing in the graph is left out.
    pub fn masked(
        &self,
        index: &GraphIndex,
        nodes: Option<Vec<Vec<ArrayRef>>>,
        edges: Option<Vec<Vec<ArrayRef>>>,
    ) -> Result<Option<Masked>> {
        let topo = &index.topology;
        let (keep_nodes, mask) = self.parts(index, nodes, edges)?;
        Ok(match (keep_nodes, mask) {
            (Some(keep), mask) => Some(Masked {
                mask: EdgeMask::induced(topo, &keep, mask.as_ref()),
                keep: Some(keep),
            }),
            (None, Some(mask)) if mask.n_kept() < mask.n_edges() => {
                Some(Masked { mask, keep: None })
            }
            (None, _) => None,
        })
    }

    /// The nodes kept (`None`: all of them) and the edges kept (`None`: all
    /// of them) once the nodes `nodes` gives and the edges `edges` gives
    /// are left out.
    fn parts(
        &self,
        index: &GraphIndex,
        nodes: Option<Vec<Vec<ArrayRef>>>,
        edges: Option<Vec<Vec<ArrayRef>>>,
    ) -> Result<(Option<Vec<bool>>, Option<EdgeMask>)> {
        let topo = &index.topology;
        // Where ids are looked up.
        let named = self.two_sided.map_or(index, |(keys, _, _)| keys);
        let mut keep_edges: Option<Vec<bool>> = None;
        if let Some(batches) = edges {
            let column = |i: usize| batches.iter().map(|b| b[i].clone()).collect::<Vec<_>>();
            let src = self.dense(named, &EXCLUDE_EDGES, column(0), true, "edge ends")?;
            let dst = self.dense(named, &EXCLUDE_EDGES, column(1), true, "edge ends")?;
            // Which table an end is of is known: the source's, then the
            // destination's.
            let end = |v: Option<u32>, side: usize| match self.two_sided {
                Some((_, two, _)) => two.end(v?, side),
                None => v,
            };
            let mut pairs: Vec<(u32, u32)> = src
                .into_iter()
                .zip(dst)
                .filter_map(|(s, d)| Some((end(s, 0)?, end(d, 1)?)))
                .collect();
            pairs.sort_unstable();
            pairs.dedup();
            let mut keep = vec![true; topo.n_edges()];
            let out = topo.out();
            let mut i = 0;
            while i < pairs.len() {
                let u = pairs[i].0;
                let end = i + pairs[i..].iter().take_while(|p| p.0 == u).count();
                let targets = &pairs[i..end];
                out.for_each_neighbor_row(u, |v, e| {
                    if targets.binary_search(&(u, v)).is_ok() {
                        keep[e as usize] = false;
                    }
                });
                i = end;
            }
            keep_edges = Some(keep);
        }
        let mut keep_nodes: Option<Vec<bool>> = None;
        if let Some(batches) = nodes {
            let column = batches.into_iter().map(|mut b| b.remove(0)).collect();
            let from_query = self.excluded.nodes_from_query;
            let dense = self.dense(named, &EXCLUDE, column, from_query, "ids")?;
            let mut keep = vec![true; topo.n_nodes()];
            let mut any = false;
            for d in dense.into_iter().flatten() {
                let d = match self.two_sided {
                    Some((keys, two, sides)) => match two.node(d) {
                        Ok(Some(d)) => d,
                        Ok(None) => continue,
                        Err(()) => return Err(self.in_both(keys, d, sides)),
                    },
                    None => d,
                };
                keep[d as usize] = false;
                any = true;
            }
            keep_nodes = any.then_some(keep);
        }
        Ok((keep_nodes, keep_edges.map(|k| EdgeMask::from_bools(&k))))
    }

    /// The id of node `v` of `keys`, given to `exclude =>`, is a key of both
    /// vertex tables.
    fn in_both(&self, keys: &GraphIndex, v: u32, sides: &Sides) -> DataFusionError {
        let id = sql_text(&keys.ids.gather_user(&[v]), 0).unwrap_or_else(|| "an id".into());
        let [source, destination] = sides.each_ref().map(|s| &s.table);
        DataFusionError::Execution(format!(
            "{}(exclude =>): {id} is a key of both vertex tables '{source}' and '{destination}' \
             of graph '{}', so it does not say which node to leave out; leave out the node's \
             edges with exclude_edges => {EDGES_QUERY}, which names each end by its table",
            self.excluded.function, self.graph
        ))
    }

    /// The node ids `columns` holds as dense nodes of `index`, cast to the
    /// graph's id type first (`None` for a NULL or an id that is not a
    /// node). An id that is not a node is skipped, and a notice says so,
    /// when `from_query`; otherwise it is an error. `what` names them in the
    /// notice.
    fn dense(
        &self,
        index: &GraphIndex,
        param: &TraversalParam,
        columns: Vec<ArrayRef>,
        from_query: bool,
        what: &str,
    ) -> Result<Vec<Option<u32>>> {
        let (function, name, graph) = (self.excluded.function.as_str(), param.name, self.graph);
        let id_type = index.ids.user_type();
        let options = CastOptions {
            safe: false,
            ..CastOptions::default()
        };
        let not_ids = |got: String| {
            DataFusionError::Execution(traversal::not_node_ids(
                function, param, graph, &id_type, &got,
            ))
        };
        let arrays = columns
            .iter()
            .map(|c| {
                // No float, boolean or date, and a string must be exactly an
                // integer on a graph with integer ids (#271).
                if let Some(row) = traversal::first_refused_node_id(c, &id_type) {
                    return Err(not_ids(
                        sql_text(c, row)
                            .unwrap_or_else(|| format!("a value of type {}", c.data_type())),
                    ));
                }
                cast_with_options(c, &id_type, &options).map_err(|e| {
                    not_ids(first_uncast(c, &id_type).unwrap_or_else(|| {
                        crate::user_message(&DataFusionError::ArrowError(Box::new(e), None))
                    }))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let ids = concat_wide(&arrays, &id_type)?;
        let dense = index
            .ids
            .dense_from_array(ids.as_ref())
            .map_err(|e| DataFusionError::Execution(format!("{function}({name} =>): {e}")))?;
        let mut missing: Vec<String> = Vec::new();
        for (row, d) in dense.iter().enumerate() {
            if d.is_none() && ids.is_valid(row) {
                let text = sql_text(&ids, row).unwrap_or_else(|| "?".into());
                if !missing.contains(&text) {
                    missing.push(text);
                }
            }
        }
        if missing.is_empty() {
            return Ok(dense);
        }
        if from_query {
            self.notifier.say(NoticeLevel::On, || {
                let ids = match missing.len() {
                    1 => format!("1 of the {what} from the query, which is not a node"),
                    n => format!("{n} of the {what} from the query, which are not nodes"),
                };
                format!("{function}({name} =>): skipped {ids} of graph '{graph}'")
            });
            return Ok(dense);
        }
        Err(DataFusionError::Execution(not_nodes(
            function, name, graph, &missing,
        )))
    }
}
