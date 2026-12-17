//! From the engine's own index (`ursa_core::Topology` and `IdMap`) to a
//! segment file, and back: the `ursa-core` feature.
//!
//! This is the seam the format graduates through. The engine builds its
//! index as it does today; [`write_topology`] lays that index out as a
//! segment, and [`read_topology`] reads a segment back into the engine's
//! types. Nothing in the engine's query path calls either yet.

use arrow::array::{Array, Int64Array, LargeStringArray, StringArray};
use ursa_core::{Adjacency, IdMap, Topology};

use crate::error::{invalid, Result};
use crate::graph::{Csr, Neighbors};
use crate::io::Session;
use crate::keys::Keys;
use crate::segment::{AdjKind, Segment};
use crate::writer::{write_base, BaseInput, Column, EdgeTable, NodeGroup, WriteOptions};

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
}
