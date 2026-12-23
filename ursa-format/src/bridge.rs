//! From the engine's own index (`ursa_core::Topology` and `IdMap`) to a
//! segment file, and back: the `ursa-core` feature.
//!
//! This is the seam the format graduates through. The engine builds its
//! index as it does today; [`write_topology`] lays that index out as a
//! segment, and [`read_topology`] reads a segment back into the engine's
//! types. Nothing in the engine's query path calls either yet.

use std::sync::Arc;

use arrow::array::{Array, ArrayRef, Int64Array, LargeStringArray, StringArray};
use arrow::buffer::{BooleanBuffer, ScalarBuffer};
use ursa_core::{Adjacency, EdgeIds, IdMap, Topology};

use crate::error::{corrupt, invalid, Result};
use crate::graph::{Csr, Neighbors};
use crate::io::{Session, Step};
use crate::keys::{Key, Keys};
use crate::meta::ColType;
use crate::segment::{AdjKind, Segment};
use crate::writer::{
    write_base, BaseInput, Column, ColumnValues, EdgeTable, NodeGroup, WriteOptions,
};

/// The edge column that holds each edge's row in the edge plan the index
/// was built from: what joins an edge back to its properties.
pub const ROW_COLUMN: &str = "ursa.row";
/// The node column that holds each node's original (first-seen) number,
/// when the build relabelled the nodes for locality (#172).
pub const ORIGINAL_COLUMN: &str = "ursa.original_id";

/// One direction of a topology, as the writer reads it. The engine's plain
/// layout keeps a node's neighbours in edge-row order; the format wants
/// them ascending, so they are sorted here (the compressed layout's already
/// are).
pub struct AdjacencyNeighbors<'a> {
    adj: &'a Adjacency,
    n_nodes: u32,
}

impl<'a> AdjacencyNeighbors<'a> {
    /// The neighbours of `adj`, an adjacency over `n_nodes` nodes.
    pub fn new(adj: &'a Adjacency, n_nodes: usize) -> Self {
        AdjacencyNeighbors {
            adj,
            n_nodes: n_nodes as u32,
        }
    }
}

impl Neighbors for AdjacencyNeighbors<'_> {
    fn n_nodes(&self) -> u32 {
        self.n_nodes
    }

    fn neighbors(&self, v: u32, out: &mut Vec<u32>) -> Result<()> {
        let at = out.len();
        let mut scratch = Vec::new();
        out.extend_from_slice(self.adj.neighbors_in(v, &mut scratch));
        if !self.adj.is_packed() {
            out[at..].sort_unstable();
        }
        Ok(())
    }
}

/// The keys of an id map, in node order.
pub fn keys_of(ids: &IdMap) -> Result<Keys> {
    let array = ids.user_id_array();
    if let Some(a) = array.as_any().downcast_ref::<Int64Array>() {
        return Ok(Keys::Int(a.values().to_vec()));
    }
    if let Some(a) = array.as_any().downcast_ref::<StringArray>() {
        return Ok(Keys::from_strs(a.iter().map(|s| s.unwrap_or(""))));
    }
    if let Some(a) = array.as_any().downcast_ref::<LargeStringArray>() {
        return Ok(Keys::from_strs(a.iter().map(|s| s.unwrap_or(""))));
    }
    Err(invalid!("node ids of type {}", array.data_type()))
}

/// Write a built index as a base segment of one vertex table and one edge
/// table. The nodes keep the numbering the topology has (the engine's
/// in-degree order, if it relabelled them, #172), so `ids` must be in that
/// numbering, as a stored index's are. With `with_in`, the in-adjacency is
/// stored too (it is built if the topology has not built it yet).
pub fn write_topology(
    topology: &Topology,
    ids: &IdMap,
    vertex_table: &str,
    edge_table: &str,
    with_in: bool,
    columns: Vec<Column>,
    opts: &WriteOptions,
) -> Result<Vec<u8>> {
    let n = topology.n_nodes();
    if ids.len() != n {
        return Err(invalid!("{} ids for {n} nodes", ids.len()));
    }
    let out = AdjacencyNeighbors::new(topology.out(), n);
    let inc = with_in.then(|| AdjacencyNeighbors::new(topology.incoming(), n));
    write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: vertex_table.to_string(),
                keys: keys_of(ids)?,
            }],
            dead: Vec::new(),
            edge_tables: vec![EdgeTable {
                name: edge_table.to_string(),
                source: vertex_table.to_string(),
                destination: vertex_table.to_string(),
                out: &out,
                in_: inc.as_ref().map(|i| i as &dyn Neighbors),
                columns: vec![],
            }],
            columns,
            // A topology has no dead ids.
        },
        opts,
    )
}

/// Read one edge table of a base segment back as a topology: a scan of its
/// out-adjacency. The nodes keep the file's numbering.
pub fn read_topology(session: &Session, segment: &Segment, edge_table: &str) -> Result<Topology> {
    let t = segment
        .edge_table(edge_table)
        .ok_or_else(|| invalid!("the segment has no edge table {edge_table:?}"))?;
    let n = segment.nodes_end();
    let (mut src, mut dst) = (Vec::new(), Vec::new());
    segment.scan(session, t, AdjKind::Out, 8 << 20, |v, ns| {
        src.extend(std::iter::repeat_n(v, ns.len()));
        dst.extend_from_slice(ns);
        Ok(())
    })?;
    Ok(Topology::build(n as usize, src, dst))
}

/// The out-adjacency of a topology as this crate's [`Csr`], neighbours
/// ascending.
pub fn csr_of(topology: &Topology) -> Result<Csr> {
    let n = topology.n_nodes();
    let adj = AdjacencyNeighbors::new(topology.out(), n);
    let mut offsets = Vec::with_capacity(n + 1);
    let mut targets = Vec::with_capacity(topology.n_edges());
    offsets.push(0u64);
    for v in 0..n as u32 {
        adj.neighbors(v, &mut targets)?;
        offsets.push(targets.len() as u64);
    }
    Ok(Csr { offsets, targets })
}

/// Everything the engine's index of one graph holds, as the file stores
/// it: [`write_index`] writes it and [`read_index`] reads it back.
pub struct IndexParts {
    /// The topology, its edge ids naming the edge's row among the rows
    /// that were kept, and its original ids if it was relabelled.
    pub topology: Arc<Topology>,
    pub ids: Arc<IdMap>,
    /// The rows of the edge plan: the kept edges and the dropped rows.
    pub n_rows: u64,
    /// Which rows of the edge plan were kept, when any was dropped (an
    /// endpoint that is NULL or not a key of the vertex table, #311).
    pub kept: Option<BooleanBuffer>,
    /// Named edge values (weights), each in edge id order.
    pub edge_columns: Vec<(String, Vec<f64>)>,
}

/// Write an engine index as a base segment of one vertex table and one
/// edge table that carries all of it: the edges and their edge ids (as each
/// edge's row in the edge plan, [`ROW_COLUMN`]), the kept rows, the original
/// ids of a relabelled topology ([`ORIGINAL_COLUMN`]), and `edge_columns`
/// (weights, in edge id order, written as `f64`). `parts.kept` and
/// `parts.n_rows` say which rows were dropped. Node `columns` are added as
/// they are. The in-adjacency is stored with `with_in`.
pub fn write_index(
    parts: &IndexParts,
    vertex_table: &str,
    edge_table: &str,
    with_in: bool,
    mut columns: Vec<Column>,
    opts: &WriteOptions,
) -> Result<Vec<u8>> {
    let topology = &parts.topology;
    let n = topology.n_nodes();
    let m = topology.n_edges();
    if parts.ids.len() != n {
        return Err(invalid!("{} ids for {n} nodes", parts.ids.len()));
    }
    // The plan row of each edge id: the identity, or the kept rows in order.
    let rows: Option<Vec<u64>> = match &parts.kept {
        None => {
            if parts.n_rows != m as u64 {
                return Err(invalid!(
                    "{} rows for {m} edges and none dropped",
                    parts.n_rows
                ));
            }
            None
        }
        Some(kept) => {
            if kept.len() as u64 != parts.n_rows || kept.count_set_bits() != m {
                return Err(invalid!("the kept rows do not match the {m} edges"));
            }
            Some(kept.set_indices().map(|r| r as u64).collect())
        }
    };
    for (name, values) in &parts.edge_columns {
        if values.len() != m {
            return Err(invalid!(
                "edge column {name:?} has {} values for {m} edges",
                values.len()
            ));
        }
    }
    // The file's slot order: each node's edges by (neighbour, edge id).
    let out = topology.out();
    let mut slot_ids: Vec<u32> = Vec::with_capacity(m);
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    for v in 0..n as u32 {
        pairs.clear();
        out.for_each_neighbor_row(v, |t, e| pairs.push((t, e)));
        pairs.sort_unstable();
        slot_ids.extend(pairs.iter().map(|&(_, e)| e));
    }
    let row_values = match &rows {
        None if parts.n_rows <= u64::from(u32::MAX) => ColumnValues::U32(slot_ids.clone()),
        None => ColumnValues::U64(slot_ids.iter().map(|&e| u64::from(e)).collect()),
        Some(rows) if parts.n_rows <= u64::from(u32::MAX) => {
            ColumnValues::U32(slot_ids.iter().map(|&e| rows[e as usize] as u32).collect())
        }
        Some(rows) => ColumnValues::U64(slot_ids.iter().map(|&e| rows[e as usize]).collect()),
    };
    let mut edge_cols = vec![Column {
        name: ROW_COLUMN.into(),
        values: row_values,
        topk: 0,
    }];
    for (name, values) in &parts.edge_columns {
        edge_cols.push(Column {
            name: name.clone(),
            values: ColumnValues::F64(slot_ids.iter().map(|&e| values[e as usize]).collect()),
            topk: 0,
        });
    }
    if let Some(original) = topology.original_ids() {
        columns.push(Column {
            name: ORIGINAL_COLUMN.into(),
            values: ColumnValues::U32(original.to_vec()),
            topk: 0,
        });
    }
    let mut opts = opts.clone();
    let mut properties = match opts.properties.take() {
        serde_json::Value::Object(m) => m,
        serde_json::Value::Null => serde_json::Map::new(),
        _ => return Err(invalid!("the properties must be an object")),
    };
    properties.insert("ursa".into(), serde_json::json!({ "rows": parts.n_rows }));
    opts.properties = serde_json::Value::Object(properties);
    let out_n = AdjacencyNeighbors::new(out, n);
    let inc = with_in.then(|| AdjacencyNeighbors::new(topology.incoming(), n));
    write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: vertex_table.to_string(),
                keys: keys_of(&parts.ids)?,
            }],
            dead: Vec::new(),
            edge_tables: vec![EdgeTable {
                name: edge_table.to_string(),
                source: vertex_table.to_string(),
                destination: vertex_table.to_string(),
                out: &out_n,
                in_: inc.as_ref().map(|i| i as &dyn Neighbors),
                columns: edge_cols,
            }],
            columns,
        },
        &opts,
    )
}

/// Read back what [`write_index`] wrote: the engine's index of the graph,
/// as the engine would have built it. Each node's edges are in edge id
/// order, as a plain topology built from the edge plan has them, so every
/// algorithm sees the same layout and gives the same answer. A whole
/// decode: reads every page of the out-adjacency, every key and the edge
/// columns.
pub fn read_index(session: &Session, segment: &Segment, edge_table: &str) -> Result<IndexParts> {
    let t = segment
        .edge_table(edge_table)
        .ok_or_else(|| invalid!("the segment has no edge table {edge_table:?}"))?;
    let n = segment.nodes_end();
    let m = segment.n_edges(t, AdjKind::Out)?;
    let m_usize = usize::try_from(m).map_err(|_| invalid!("{m} edges"))?;
    if m > u64::from(u32::MAX) {
        return Err(invalid!("{m} edges is more than an engine index holds"));
    }
    let n_rows = segment
        .meta()
        .properties
        .get("ursa")
        .and_then(|u| u.get("rows"))
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| invalid!("the segment was not written from an engine index"))?;
    let row_col = segment
        .edge_column(t, ROW_COLUMN)
        .ok_or_else(|| invalid!("the segment has no {ROW_COLUMN} column"))?;

    let mut offsets: Vec<u64> = Vec::with_capacity(n as usize + 1);
    let mut targets: Vec<u32> = Vec::with_capacity(m_usize);
    offsets.push(0);
    let mut next = 0u32;
    segment.scan(session, t, AdjKind::Out, 8 << 20, |v, ns| {
        while next < v {
            offsets.push(targets.len() as u64);
            next += 1;
        }
        targets.extend_from_slice(ns);
        offsets.push(targets.len() as u64);
        next = v + 1;
        Ok(())
    })?;
    while (offsets.len() as u64) < u64::from(n) + 1 {
        offsets.push(targets.len() as u64);
    }
    if targets.len() != m_usize {
        return Err(corrupt!(
            "the out-adjacency holds {} edges, not {m}",
            targets.len()
        ));
    }

    let read_column = |col: usize| -> Result<Vec<f64>> {
        let mut values = Vec::with_capacity(m_usize);
        let chunk = 1u64 << 22;
        let mut at = 0u64;
        while at < m {
            let end = (at + chunk).min(m);
            let mut part = Vec::new();
            session.run(|ctx| {
                part.clear();
                segment.edge_values(ctx, t, col, at..end, &mut part)
            })?;
            values.extend_from_slice(&part);
            at = end;
        }
        Ok(values)
    };
    // Plan rows by slot, and from them the edge ids: an edge's id is its
    // row's rank among the kept rows.
    let rows: Vec<u64> = read_column(row_col)?
        .into_iter()
        .map(|r| r as u64)
        .collect();
    let mut by_row: Vec<u32> = (0..m_usize as u32).collect();
    by_row.sort_unstable_by_key(|&s| rows[s as usize]);
    let mut slot_ids = vec![0u32; m_usize];
    for (id, &slot) in by_row.iter().enumerate() {
        slot_ids[slot as usize] = id as u32;
    }
    if by_row
        .windows(2)
        .any(|w| rows[w[0] as usize] >= rows[w[1] as usize])
        || rows.iter().any(|&r| r >= n_rows)
    {
        return Err(corrupt!(
            "the edges' rows are not distinct rows of the plan"
        ));
    }
    let kept = (n_rows != m).then(|| {
        let mut bits = vec![false; n_rows as usize];
        for &r in &rows {
            bits[r as usize] = true;
        }
        BooleanBuffer::from(bits)
    });
    // Each node's slots in edge id order, as the engine builds them.
    let mut order: Vec<usize> = Vec::new();
    let (mut t2, mut e2) = (Vec::with_capacity(m_usize), Vec::with_capacity(m_usize));
    for v in 0..n as usize {
        let (s, e) = (offsets[v] as usize, offsets[v + 1] as usize);
        order.clear();
        order.extend(s..e);
        order.sort_unstable_by_key(|&k| slot_ids[k]);
        t2.extend(order.iter().map(|&k| targets[k]));
        e2.extend(order.iter().map(|&k| slot_ids[k]));
    }
    let mut edge_columns = Vec::new();
    for c in segment.edge_columns(t).collect::<Vec<_>>() {
        if c.name == ROW_COLUMN {
            continue;
        }
        let col = segment.edge_column(t, &c.name).expect("listed");
        let by_slot = read_column(col)?;
        let mut by_id = vec![0f64; m_usize];
        for (slot, &id) in slot_ids.iter().enumerate() {
            by_id[id as usize] = by_slot[slot];
        }
        edge_columns.push((c.name.clone(), by_id));
    }
    let out = Adjacency {
        offsets: ScalarBuffer::from(offsets),
        targets: ScalarBuffer::from(t2),
        edge_ids: EdgeIds::built(ScalarBuffer::from(e2)),
        packed: None,
    };
    let mut topology = Topology::from_parts(n as usize, out, None).map_err(|e| corrupt!("{e}"))?;
    if let Some(c) = segment.column(ORIGINAL_COLUMN) {
        if segment.columns().nth(c).map(|c| c.ty) != Some(ColType::U32) {
            return Err(corrupt!("{ORIGINAL_COLUMN} is not a u32 column"));
        }
        let mut original = Vec::new();
        session.run(|ctx| {
            original.clear();
            segment.values(ctx, c, 0..n, &mut original)
        })?;
        let original: Vec<u32> = original.into_iter().map(|o| o as u32).collect();
        topology = topology
            .with_original_ids(ScalarBuffer::from(original))
            .map_err(|e| corrupt!("{e}"))?;
    }
    Ok(IndexParts {
        topology: Arc::new(topology),
        ids: Arc::new(read_ids(session, segment, n)?),
        n_rows,
        kept,
        edge_columns,
    })
}

/// The keys of nodes `0..n` as an id map.
fn read_ids(session: &Session, segment: &Segment, n: u32) -> Result<IdMap> {
    let mut keys: Vec<Key> = Vec::with_capacity(n as usize);
    let chunk = 1u32 << 20;
    let mut at = 0u32;
    while at < n {
        let nodes: Vec<u32> = (at..(at + chunk).min(n)).collect();
        let mut part = Vec::new();
        session.run(|ctx| -> Result<Step<()>> {
            part.clear();
            segment.keys_of(ctx, &nodes, &mut part)
        })?;
        keys.extend(part);
        at = (at + chunk).min(n);
    }
    let array: ArrayRef = match keys.first() {
        Some(Key::Bytes(_)) => {
            let strs: Result<Vec<&str>> = keys
                .iter()
                .map(|k| match k {
                    Key::Bytes(b) => std::str::from_utf8(b)
                        .map_err(|_| invalid!("a key is not UTF-8, which an engine id must be")),
                    Key::Int(_) => Err(corrupt!("keys of two types")),
                })
                .collect();
            Arc::new(StringArray::from(strs?))
        }
        _ => Arc::new(Int64Array::from(
            keys.iter()
                .map(|k| match k {
                    Key::Int(i) => Ok(*i),
                    Key::Bytes(_) => Err(corrupt!("keys of two types")),
                })
                .collect::<Result<Vec<i64>>>()?,
        )),
    };
    IdMap::from_stored_ids(array, None).map_err(|e| invalid!("the keys are not ids: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::MemSource;
    use crate::keys::KeyRef;
    use crate::segment::OpenOptions;
    use crate::view::{Direction, View};
    use ursa_core::NodeOrder;

    #[test]
    fn a_topology_round_trips_through_a_segment() {
        // 200 nodes, a few hubs, parallel edges, in the engine's in-degree order.
        let n = 200usize;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for i in 0..3000u32 {
            src.push((i * 7 + i / 13) % n as u32);
            dst.push((i * i + 3) % 17 * (i % 11) % n as u32);
        }
        let ids = IdMap::from_ids((0..n as i64).map(|i| i * 10 + 5));
        for (order, compressed) in [
            (NodeOrder::AsGiven, false),
            (NodeOrder::InDegree, false),
            (NodeOrder::InDegree, true),
        ] {
            let mut topo = Topology::build_ordered(n, src.clone(), dst.clone(), order);
            if compressed {
                topo = topo.compressed(None);
            }
            let ids = match topo.original_ids() {
                Some(original) => ids.reordered(original),
                None => ids.clone(),
            };
            let bytes = write_topology(
                &topo,
                &ids,
                "v",
                "e",
                true,
                vec![],
                &WriteOptions::default(),
            )
            .unwrap();
            let mut session = Session::new();
            let file = session.add_file(MemSource::new(bytes));
            let segment = session
                .run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
                .unwrap();
            segment.verify_all(&session).unwrap();

            // The same graph by key: each key's out- and in-neighbours' keys.
            let view = View::single(segment.clone()).unwrap();
            let t = view.edge_table("e").unwrap();
            let want = csr_of(&topo).unwrap();
            let want_in = want.transpose();
            let keys = keys_of(&ids).unwrap();
            for v in 0..n as u32 {
                let found = session
                    .run(|ctx| view.lookup(ctx, "v", keys.get(v as usize)))
                    .unwrap();
                assert_eq!(found, Some(v));
                for (dir, want) in [(Direction::Out, &want), (Direction::In, &want_in)] {
                    let mut got = Vec::new();
                    session
                        .run(|ctx| view.neighbors(ctx, t, dir, v, &mut got))
                        .unwrap();
                    assert_eq!(got, want.of(v));
                }
            }
            assert!(matches!(keys.get(0), KeyRef::Int(_)));

            // And back to a topology with the same edges.
            let back = read_topology(&session, &segment, "e").unwrap();
            assert_eq!(back.n_edges(), topo.n_edges());
            assert_eq!(csr_of(&back).unwrap(), want);
        }
    }

    /// The out-adjacency as `(target, edge id)` per node, in slot order.
    fn slots(t: &Topology) -> Vec<Vec<(u32, u32)>> {
        (0..t.n_nodes() as u32)
            .map(|v| {
                let mut s = Vec::new();
                t.out().for_each_neighbor_row(v, |n, e| s.push((n, e)));
                s
            })
            .collect()
    }

    #[test]
    fn an_engine_index_round_trips_whole() {
        use ursa_core::algo::{connected_components_weak, pagerank, pagerank_weighted};
        let n = 300usize;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for i in 0..4000u32 {
            src.push((i * 7 + i / 13) % n as u32);
            dst.push((i * i + 3) % 17 * (i % 11) % n as u32);
        }
        let m = src.len();
        let weights: Vec<f64> = (0..m).map(|e| 1.0 + (e % 7) as f64 / 4.0).collect();
        // Every third row of a plan of 1.5 x m rows was dropped.
        let n_rows = (m + m / 2) as u64;
        let mut bits = vec![true; n_rows as usize];
        let mut dropped = 0;
        for r in (0..n_rows as usize).step_by(3) {
            if dropped < m / 2 {
                bits[r] = false;
                dropped += 1;
            }
        }
        let kept = BooleanBuffer::from(bits);
        let ids = IdMap::from_ids((0..n as i64).map(|i| i * 10 + 5));
        for (order, compressed, with_kept, with_in) in [
            (NodeOrder::AsGiven, false, false, true),
            (NodeOrder::InDegree, false, true, true),
            (NodeOrder::InDegree, true, true, false),
        ] {
            let mut topo = Topology::build_ordered(n, src.clone(), dst.clone(), order);
            if compressed {
                topo = topo.compressed(None);
            }
            let ids = match topo.original_ids() {
                Some(original) => ids.reordered(original),
                None => ids.clone(),
            };
            let parts = IndexParts {
                topology: Arc::new(topo),
                ids: Arc::new(ids),
                n_rows: if with_kept { n_rows } else { m as u64 },
                kept: with_kept.then(|| kept.clone()),
                edge_columns: vec![("w".into(), weights.clone())],
            };
            let bytes =
                write_index(&parts, "v", "e", with_in, vec![], &WriteOptions::default()).unwrap();
            let mut session = Session::new();
            let file = session.add_file(MemSource::new(bytes));
            let segment = session
                .run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
                .unwrap();
            segment.verify_all(&session).unwrap();
            let back = read_index(&session, &segment, "e").unwrap();

            // The same index: ids, rows, weights, original ids, and each
            // node's edges in edge id order with the same ids.
            let topo = &parts.topology;
            assert_eq!(back.n_rows, parts.n_rows);
            assert_eq!(back.kept, parts.kept);
            assert_eq!(back.edge_columns, parts.edge_columns);
            assert_eq!(back.topology.original_ids(), topo.original_ids());
            assert_eq!(keys_of(&back.ids).unwrap(), keys_of(&parts.ids).unwrap());
            let mut want = slots(topo);
            if compressed {
                // The compressed layout keeps (target, row) order; the file
                // gives the plain layout's edge id order.
                for s in &mut want {
                    s.sort_unstable_by_key(|&(_, e)| e);
                }
            }
            assert_eq!(slots(&back.topology), want);

            // And the same answers, bit for bit.
            let p = pagerank(topo, None, Default::default());
            let q = pagerank(&back.topology, None, Default::default());
            if !compressed {
                assert_eq!(p.scores, q.scores);
            } else {
                let d = p.scores.iter().zip(&q.scores).map(|(a, b)| (a - b).abs());
                assert!(d.fold(0.0, f64::max) < 1e-12);
            }
            let p = pagerank_weighted(topo, &weights, None, Default::default());
            let q = pagerank_weighted(
                &back.topology,
                &back.edge_columns[0].1,
                None,
                Default::default(),
            );
            if !compressed {
                assert_eq!(p.scores, q.scores);
            }
            assert_eq!(
                connected_components_weak(topo, None),
                connected_components_weak(&back.topology, None)
            );
        }
    }

    #[test]
    fn a_weighted_one_hop_is_three_rounds() {
        let n = 50u32;
        let edges: Vec<(u32, u32)> = (0..n)
            .flat_map(|v| [(v, (v + 1) % n), (v, (v + 7) % n)])
            .collect();
        let (src, dst): (Vec<u32>, Vec<u32>) = edges.iter().copied().unzip();
        let topo = Topology::build(n as usize, src, dst);
        let weights: Vec<f64> = (0..edges.len()).map(|e| e as f64).collect();
        let parts = IndexParts {
            topology: Arc::new(topo),
            ids: Arc::new(IdMap::from_ids((0..i64::from(n)).map(|i| i + 100))),
            n_rows: edges.len() as u64,
            kept: None,
            edge_columns: vec![("w".into(), weights)],
        };
        let bytes = write_index(&parts, "v", "e", true, vec![], &WriteOptions::default()).unwrap();
        let mut session = Session::new();
        let file = session.add_file(MemSource::new(bytes));
        let segment = session
            .run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
            .unwrap();
        let view = View::single(segment).unwrap();
        let t = view.edge_table("e").unwrap();
        let w = view.edge_column(t, "w").unwrap();
        session.drop_cache();
        let before = session.stats();
        let hop = session
            .run(|ctx| {
                view.one_hop(
                    ctx,
                    &crate::view::OneHopQuery {
                        vertex_table: "v",
                        key: KeyRef::Int(110),
                        edge_table: t,
                        dir: Direction::Out,
                        with_keys: true,
                        column: None,
                        edge_column: Some(w),
                    },
                )
            })
            .unwrap()
            .unwrap();
        // Node 10 follows 11 (row 20) and 17 (row 21).
        assert_eq!(hop.neighbors, vec![11, 17]);
        assert_eq!(hop.edge_values, vec![20.0, 21.0]);
        assert!(session.stats().since(&before).rounds <= 3);
        // In-bound edge values are not readable yet.
        let err = session.run(|ctx| {
            view.one_hop(
                ctx,
                &crate::view::OneHopQuery {
                    vertex_table: "v",
                    key: KeyRef::Int(110),
                    edge_table: t,
                    dir: Direction::In,
                    with_keys: false,
                    column: None,
                    edge_column: Some(w),
                },
            )
        });
        assert!(err.is_err());
    }
}
