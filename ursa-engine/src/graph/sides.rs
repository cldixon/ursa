//! An edge table between two vertex tables, for the functions of two-mode
//! graphs (`bipartite_projection`, `bipartite_sets`, `max_matching`;
//! URSA-243).
//!
//! `applies_to SOURCE KEY (src) REFERENCES ad (id) DESTINATION KEY (dst)
//! REFERENCES model (id)` declares a two-mode graph: its sides are the two
//! vertex tables. A node is then a row of one of them, so what names a node
//! is the table and the key together: customer 7 and product 7 are two nodes.
//!
//! **The index** the node builds knows keys only. It is built as every graph
//! with a vertex table is, streamed and cached, from the keys of the source's
//! table and then the destination's ([`Sides::keys_plan`]), so there a key of
//! both tables is one node, and an edge whose source is a key of the
//! destination's table alone is kept. [`TwoSided::of`] puts both right, once
//! per index: it reads the keys with the table each is of, and
//!
//! - where no key is in both tables and every edge goes from a key of the
//!   source's table to one of the destination's, which is usual, the index is
//!   already right, and runs the call as it is;
//! - otherwise it makes a second index from the first, with a node per row of
//!   each table and the edges that join the two.
//!
//! Either way a node's number in node order says its side: the source's table
//! first, in its order, then the destination's. A key that is twice in one
//! table, or NULL, is refused, as in a graph of one vertex table (#411).
//!
//! **Key types** may differ between the tables. The index then reads both as
//! strings, and each output column that is of one side has its table's type.

use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, AsArray, BooleanBufferBuilder};
use datafusion::arrow::compute::{cast, sort_to_indices};
use datafusion::arrow::datatypes::{DataType, Field, Int64Type, Schema};
use datafusion::common::{Column, TableReference};
use datafusion::error::{DataFusionError, Result};
use datafusion::logical_expr::{
    cast as cast_expr, lit, Expr, ExprSchemable, LogicalPlan, LogicalPlanBuilder, TableSource,
};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use ursa_core::id_map::Nodes;
use ursa_core::topology::{Direction, Topology};
use ursa_core::{IdError, IdMap, KeyRows};

use super::exec::sql_text;
use super::functions::plan;
use super::index::GraphIndex;
use super::node::id_type;
use super::provenance;
use super::traversal::Traversal;
use super::vertex_keys::{key_error, VERTEX_KEY};
use super::{GraphDef, VertexTable};

/// The column of the keys' plan that says which table a key is of: 0 for the
/// source's, 1 for the destination's.
const SIDE: &str = "__ursa_side";

/// No node.
const NONE: u32 = u32::MAX;

/// An edge table between two vertex tables, as a call names it.
#[derive(Debug, Clone)]
pub struct TwoTables {
    /// The graph and the edge table; no vertex table.
    pub def: GraphDef,
    pub source: VertexTable,
    pub destination: VertexTable,
    /// The side whose vertex table the call names, if it names one: 0 for the
    /// source's, 1 for the destination's.
    pub named: Option<usize>,
}

impl TwoTables {
    /// `traversal` on the side whose vertex table the call names.
    /// `direction` is whether the call gives one too.
    pub(super) fn on_the_side_named(
        &self,
        traversal: &mut Traversal,
        direction_given: bool,
    ) -> Result<()> {
        let (Some(side), Traversal::BipartiteProjection { direction, .. }) =
            (self.named, traversal)
        else {
            return Ok(());
        };
        let named = [Direction::Out, Direction::In][side];
        if direction_given && *direction != named {
            let (table, end, other, right, wrong) = match side {
                0 => (&self.source, "source", &self.destination, "out", "in"),
                _ => (&self.destination, "destination", &self.source, "in", "out"),
            };
            let (graph, edges) = (&self.def.name, &self.def.edges.name);
            return Err(plan(format!(
                "bipartite_projection({graph}, {table}, {edges}) projects onto '{table}', the \
                 {end}'s vertex table of '{edges}', which is direction => '{right}'; got \
                 direction => '{wrong}'. Leave direction out, or name the other side: \
                 bipartite_projection({graph}, {other}, {edges})",
                table = table.name,
                other = other.name,
            )));
        }
        *direction = named;
        Ok(())
    }
}

/// One side: its vertex table.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Side {
    /// The vertex table's element name.
    pub table: String,
    /// Its key column.
    pub key: String,
    /// The node id type of its keys: `Int64` or `Utf8`.
    pub id_type: DataType,
}

/// The two sides, the source's first.
pub type Sides = [Side; 2];

/// The sides of `tables`, whose endpoint columns are of types `ends`.
/// `source_of` gives a table's source.
pub(super) fn sides(
    tables: &TwoTables,
    ends: [&DataType; 2],
    source_of: &dyn Fn(&TableReference) -> Result<Arc<dyn TableSource>>,
) -> Result<(Sides, LogicalPlan)> {
    let graph = &tables.def.name;
    let mut found = Vec::with_capacity(2);
    let mut keys = Vec::with_capacity(2);
    for (v, end) in [&tables.source, &tables.destination].into_iter().zip(ends) {
        let key = Expr::Column(Column::new(Some(v.table.clone()), &v.key));
        let source = source_of(&v.table).map_err(|e| {
            plan(format!(
                "graph '{graph}': its vertex table cannot be read: {}",
                crate::user_message(&e)
            ))
        })?;
        let scan = LogicalPlanBuilder::scan(v.table.clone(), source, None)?;
        let key_type = key.get_type(scan.schema()).map_err(|e| {
            plan(format!(
                "graph '{graph}': the vertex table '{}' has no key column '{}': {}",
                v.table,
                v.key,
                crate::user_message(&e)
            ))
        })?;
        let ty = match (id_type(&key_type), id_type(end)) {
            (Some(k), Some(e)) if k == e => k,
            _ => {
                return Err(plan(format!(
                    "graph '{graph}': the key of vertex table '{}' is {key_type}, but the edge \
                     endpoints that refer to it are {end}; both must be integers or both strings",
                    v.table
                )))
            }
        };
        found.push(Side {
            table: v.name.clone(),
            key: v.key.clone(),
            id_type: ty,
        });
        keys.push((scan, key, key_type));
    }
    let found: Sides = found.try_into().expect("two tables");
    let to = common_type(&found);
    let mut plans = keys.into_iter().zip(0i64..).map(|((scan, key, ty), side)| {
        let key = match ty == to {
            true => key,
            false => cast_expr(key, to.clone()),
        };
        scan.project(vec![key.alias(VERTEX_KEY), lit(side).alias(SIDE)])
    });
    let (source, destination) = (plans.next(), plans.next());
    let source = source.expect("two tables")?;
    let destination = destination.expect("two tables")?.build()?;
    Ok((found, source.union(destination)?.build()?))
}

/// The type an index over `sides` reads their keys as: their own, or a string
/// if one is an integer and the other a string.
pub(super) fn common_type(sides: &Sides) -> DataType {
    match sides[0].id_type == sides[1].id_type {
        true => sides[0].id_type.clone(),
        false => DataType::Utf8,
    }
}

/// `schema`, of `traversal`'s output, with each column of one side's nodes
/// labelled with its vertex table and given its keys' type. A column of both
/// sides' nodes has no label.
pub(super) fn labelled(
    schema: Schema,
    graph: &str,
    traversal: &Traversal,
    sides: &Sides,
) -> Schema {
    let side_of = |column: usize| match traversal {
        Traversal::BipartiteProjection { direction, .. } if column < 2 => {
            Some(usize::from(*direction == Direction::In))
        }
        Traversal::MaxMatching if column < 2 => Some(column),
        _ => None,
    };
    let fields = schema.fields().iter().enumerate().map(|(i, f)| {
        let Some(side) = side_of(i) else {
            return f.as_ref().clone();
        };
        let field = Field::new(f.name(), sides[side].id_type.clone(), f.is_nullable());
        let role = f.metadata().get(provenance::ROLE).map(String::as_str);
        let role = role.unwrap_or(provenance::ROLE_NODE);
        provenance::field(field, role, graph, Some(&sides[side].table))
    });
    Schema::new(fields.collect::<Vec<_>>())
}

/// An index of keys as a graph of two sides (see the module docs).
#[derive(Debug)]
pub(super) struct TwoSided {
    /// How many nodes are the source's table's: the first ones in node order.
    pub(super) n_source: u32,
    /// The index made for it, where the index of keys does not do.
    split: Option<Split>,
}

#[derive(Debug)]
struct Split {
    index: Arc<GraphIndex>,
    /// For each node of the index of keys, its node of each side; `NONE` if
    /// the key is not in that side's table.
    of: [Vec<u32>; 2],
}

impl TwoSided {
    /// The two sides of `index`, an index of the keys `rows`: batches of two
    /// columns, keys and which table each is of ([`sides`]).
    pub(super) fn of(
        index: &GraphIndex,
        graph: &str,
        sides: &Sides,
        rows: Vec<Vec<ArrayRef>>,
    ) -> Result<Self> {
        let n = index.ids.len();
        let mut of = [vec![NONE; n], vec![NONE; n]];
        // Each side's nodes in the order of its table.
        let mut nodes: [Vec<u32>; 2] = [Vec::new(), Vec::new()];
        let mut twice: [Vec<u32>; 2] = [Vec::new(), Vec::new()];
        let mut nulls = [0u64; 2];
        for batch in rows {
            let keys = match (batch[0].data_type(), index.ids.user_type()) {
                (DataType::Utf8View, DataType::Utf8) => Arc::clone(&batch[0]),
                (_, to) => cast(&batch[0], &to)?,
            };
            let side = batch[1].as_primitive::<Int64Type>();
            let dense = index
                .ids
                .dense_from_array(keys.as_ref())
                .map_err(|e| DataFusionError::Execution(format!("graph '{graph}': {e}")))?;
            for (row, node) in dense.into_iter().enumerate() {
                let s = side.value(row) as usize;
                match node {
                    _ if keys.is_null(row) => nulls[s] += 1,
                    // The index was built from these keys, read just before.
                    None => {
                        return Err(DataFusionError::Execution(format!(
                            "graph '{graph}': vertex table '{}' changed while it was read; run \
                             the query again",
                            sides[s].table
                        )))
                    }
                    Some(v) if of[s][v as usize] != NONE => twice[s].push(v),
                    Some(v) => {
                        of[s][v as usize] = nodes[s].len() as u32;
                        nodes[s].push(v);
                    }
                }
            }
        }
        for (s, side) in sides.iter().enumerate() {
            let rows = KeyRows {
                duplicates: twice[s].len() as u64,
                nulls: nulls[s],
                duplicate: smallest(&index.ids, &twice[s], &side.id_type)?,
            };
            if !rows.is_unique() {
                let quoted = side.id_type == DataType::Utf8;
                return Err(key_error(graph, &side.table, &side.key, &rows, quoted));
            }
        }
        let n_source = nodes[0].len() as u32;
        if nodes[0].len() + nodes[1].len() >= NONE as usize {
            return Err(DataFusionError::Execution(format!(
                "graph '{graph}': {}",
                IdError::TooManyNodes
            )));
        }
        for v in of[1].iter_mut().filter(|v| **v != NONE) {
            *v += n_source;
        }
        let split = match already_two_sided(&index.topology, &of, n_source) {
            true => None,
            false => Some(Split::new(index, of, &nodes)?),
        };
        Ok(Self { n_source, split })
    }

    /// The index to run a call on, given the index of keys.
    pub(super) fn index(&self, keys: &Arc<GraphIndex>) -> Arc<GraphIndex> {
        Arc::clone(self.split.as_ref().map_or(keys, |s| &s.index))
    }

    /// The node of side `side` with the key that is node `v` of the index of
    /// keys, if that side's table has it.
    pub(super) fn end(&self, v: u32, side: usize) -> Option<u32> {
        match &self.split {
            // An end on the other side has no edge the right way round.
            None => Some(v),
            Some(split) => Some(split.of[side][v as usize]).filter(|&v| v != NONE),
        }
    }

    /// The node whose key is node `v` of the index of keys; `Err` if both
    /// tables have the key.
    pub(super) fn node(&self, v: u32) -> std::result::Result<Option<u32>, ()> {
        let Some(split) = &self.split else {
            return Ok(Some(v));
        };
        match (split.of[0][v as usize], split.of[1][v as usize]) {
            (NONE, NONE) => Ok(None),
            (v, NONE) | (NONE, v) => Ok(Some(v)),
            _ => Err(()),
        }
    }
}

impl Split {
    fn new(index: &GraphIndex, of: [Vec<u32>; 2], nodes: &[Vec<u32>; 2]) -> Result<Self> {
        // The edges from one table to the other, in the order of their rows.
        let mut rows: Vec<(u32, u32, u32)> = Vec::new();
        for (u, &src) in of[0].iter().enumerate() {
            if src != NONE {
                index
                    .topology
                    .out()
                    .for_each_neighbor_row(u as u32, |v, e| {
                        if of[1][v as usize] != NONE {
                            rows.push((e, src, of[1][v as usize]));
                        }
                    });
            }
        }
        rows.sort_unstable();
        let read = index.topology.n_edges() + index.n_dropped() as usize;
        let mut kept = BooleanBufferBuilder::new(read);
        kept.append_n(read, false);
        for row in &rows {
            kept.set_bit(index.edge_row(row.0) as usize, true);
        }
        let dropped = (read - rows.len()) as u64;
        let n = nodes[0].len() + nodes[1].len();
        let topology = Topology::build(
            n,
            rows.iter().map(|r| r.1).collect(),
            rows.iter().map(|r| r.2).collect(),
        );
        // A key of both tables is there twice. No id is looked up in this
        // map: the index of keys is asked, then `of`.
        let list = nodes.concat();
        let ids = match index.ids.user_ids(Nodes::List(&list)) {
            // More strings than a `Utf8` column holds (URSA-45).
            Err(IdError::IdBytesOverflow) => index
                .ids
                .view_ids(Nodes::List(&list))
                .map(|ids| Arc::new(ids) as ArrayRef)
                .ok_or(IdError::IdBytesOverflow),
            ids => ids,
        };
        let ids = ids
            .and_then(|ids| IdMap::from_stored_ids(ids, None))
            .map_err(|e| DataFusionError::Execution(format!("the ids of two tables: {e}")))?;
        let index = GraphIndex::new(Arc::new(topology), Arc::new(ids))
            .with_dropped(dropped, Some(kept.finish()));
        Ok(Self {
            index: Arc::new(index),
            of,
        })
    }
}

/// Whether an index of keys is the graph of the two sides `of` as it stands:
/// its nodes are numbered as theirs, and every edge goes from a node of the
/// source's side (the first `n_source`) to one of the destination's.
fn already_two_sided(topo: &Topology, of: &[Vec<u32>; 2], n_source: u32) -> bool {
    let holds = |v: u32| {
        let at = topo.original_id(v);
        match (of[0][v as usize], of[1][v as usize]) {
            (s, NONE) => {
                let back = |w| topo.original_id(w) < n_source;
                s == at && !topo.out().any_neighbor(v, back)
            }
            (NONE, d) => d == at && topo.out().degree(v) == 0,
            _ => false,
        }
    };
    let n = topo.n_nodes() as u32;
    #[cfg(not(target_arch = "wasm32"))]
    return (0..n).into_par_iter().with_min_len(1 << 12).all(holds);
    #[cfg(target_arch = "wasm32")]
    (0..n).all(holds)
}

/// The smallest key of `nodes`, as text, read as `ty`.
fn smallest(ids: &IdMap, nodes: &[u32], ty: &DataType) -> Result<Option<String>> {
    if nodes.is_empty() {
        return Ok(None);
    }
    let keys = cast(&ids.gather_user(nodes), ty)?;
    let first = sort_to_indices(&keys, None, Some(1))?.value(0) as usize;
    // Without the quotes `sql_text` gives a string: `key_error` quotes it.
    Ok(match keys.as_string_opt::<i32>() {
        Some(keys) => Some(keys.value(first).to_string()),
        None => sql_text(&keys, first),
    })
}
