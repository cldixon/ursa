//! A graph as a reader sees it: one base segment and the delta segments
//! after it, merged on read.
//!
//! **What a delta means.** Deltas apply in order. Each one, to the graph
//! before it:
//!
//! 1. adds its new nodes, whose ids continue the id space;
//! 2. deletes its deleted edges: for each `(source, destination)` it lists,
//!    one copy of that edge, if there is one (a parallel edge is listed once
//!    per copy to delete);
//! 3. adds its added edges;
//! 4. deletes its dead nodes, and with them every edge at them, for good: a
//!    node id is never used again, so a later edge at a dead node is not an
//!    edge.
//!
//! Deletes before adds is what makes two deltas mergeable into one with the
//! same meaning (see the spec, "Merging deltas").
//!
//! **What it costs.** A node's neighbours are its base page and, for each
//! delta, the delta's pages of added and deleted edges for that node: all
//! independent, so they go out in the same round. Deltas add requests to a
//! read, never rounds.

use std::collections::HashSet;

use crate::error::{corrupt, invalid, Error, Result};
use crate::io::{Ctx, Step};
use crate::keys::{Key, KeyRef};
use crate::meta::SegmentKind;
use crate::segment::{AdjKind, Segment};

/// The direction to follow edges in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// From a node to the nodes its edges point at.
    Out,
    /// From a node to the nodes whose edges point at it.
    In,
}

#[derive(Debug, Clone)]
struct TableRt {
    name: String,
    source: String,
    destination: String,
    /// The table's index in each segment (base first), if the segment has it.
    in_segment: Vec<Option<usize>>,
}

/// A base and its deltas, read as one graph.
#[derive(Debug, Clone)]
pub struct View {
    segments: Vec<Segment>,
    tables: Vec<TableRt>,
    dead: HashSet<u32>,
    n_nodes: u32,
}

/// A node, its neighbours, and what was asked for about them.
#[derive(Debug, Clone, PartialEq)]
pub struct OneHop {
    pub node: u32,
    pub neighbors: Vec<u32>,
    /// The neighbours' keys, if asked for.
    pub keys: Vec<Key>,
    /// The neighbours' values in the column asked for, if any.
    pub values: Vec<f64>,
    /// The edges' values in the edge column asked for, if any: one an
    /// edge, beside `neighbors`.
    pub edge_values: Vec<f64>,
}

/// What [`View::one_hop`] reads.
#[derive(Debug, Clone, Copy)]
pub struct OneHopQuery<'a> {
    /// The vertex table the key is in.
    pub vertex_table: &'a str,
    pub key: KeyRef<'a>,
    /// The edge table to follow, by index ([`View::edge_table`]).
    pub edge_table: usize,
    pub dir: Direction,
    /// Whether to read the neighbours' keys.
    pub with_keys: bool,
    /// A column of the base to read the neighbours' values in.
    pub column: Option<usize>,
    /// An edge column of the edge table ([`View::edge_column`]) to read the
    /// edges' values in: a weight, say. Out direction and a base without
    /// deltas only, in this version.
    pub edge_column: Option<usize>,
}

/// `(cur ∖ del) ⊎ add` on sorted multisets, into `out`.
fn apply(cur: &[u32], del: &[u32], add: &[u32], out: &mut Vec<u32>) {
    out.clear();
    out.reserve(cur.len() + add.len());
    let (mut d, mut a) = (0usize, 0usize);
    for &x in cur {
        while d < del.len() && del[d] < x {
            d += 1;
        }
        if d < del.len() && del[d] == x {
            d += 1;
            continue;
        }
        while a < add.len() && add[a] <= x {
            out.push(add[a]);
            a += 1;
        }
        out.push(x);
    }
    out.extend_from_slice(&add[a..]);
}

impl View {
    /// The view of `base` alone.
    pub fn single(base: Segment) -> Result<View> {
        View::new(base, Vec::new())
    }

    /// The view of `base` with `deltas` applied in order. The segments must
    /// chain: one id epoch, each delta's new nodes starting where the ones
    /// before it end.
    pub fn new(base: Segment, deltas: Vec<Segment>) -> Result<View> {
        if base.meta().kind != SegmentKind::Base {
            return Err(invalid!("a view's first segment must be a base"));
        }
        let epoch = base.meta().epoch;
        let mut n_nodes = base.nodes_end();
        let mut dead: HashSet<u32> = base.dead().iter().copied().collect();
        for d in &deltas {
            let m = d.meta();
            if m.kind != SegmentKind::Delta {
                return Err(invalid!("only a view's first segment may be a base"));
            }
            if m.epoch != epoch {
                return Err(invalid!(
                    "a delta of id epoch {} over a base of epoch {epoch}",
                    m.epoch
                ));
            }
            if m.node_start != n_nodes {
                return Err(invalid!(
                    "a delta whose nodes start at {} over a graph of {n_nodes}",
                    m.node_start
                ));
            }
            n_nodes = d.nodes_end();
            dead.extend(d.dead().iter().copied());
        }
        let mut segments = vec![base];
        segments.extend(deltas);
        let mut tables: Vec<TableRt> = Vec::new();
        for (si, s) in segments.iter().enumerate() {
            for (ti, e) in s.meta().edge_tables.iter().enumerate() {
                let t = match tables.iter_mut().find(|t| t.name == e.name) {
                    Some(t) => t,
                    None => {
                        tables.push(TableRt {
                            name: e.name.clone(),
                            source: e.source.clone(),
                            destination: e.destination.clone(),
                            in_segment: vec![None; segments.len()],
                        });
                        tables.last_mut().expect("just pushed")
                    }
                };
                if t.source != e.source || t.destination != e.destination {
                    return Err(invalid!(
                        "edge table {:?} joins different vertex tables in two segments",
                        e.name
                    ));
                }
                t.in_segment[si] = Some(ti);
            }
        }
        Ok(View {
            segments,
            tables,
            dead,
            n_nodes,
        })
    }

    /// The size of the node id space (dead ids included).
    pub fn n_nodes(&self) -> u32 {
        self.n_nodes
    }

    /// The id epoch.
    pub fn epoch(&self) -> u32 {
        self.segments[0].meta().epoch
    }

    /// The base segment.
    pub fn base(&self) -> &Segment {
        &self.segments[0]
    }

    /// The segments, base first.
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Whether `v` is a dead node id.
    pub fn is_dead(&self, v: u32) -> bool {
        self.dead.contains(&v)
    }

    /// The dead node ids, ascending.
    pub fn dead(&self) -> Vec<u32> {
        let mut d: Vec<u32> = self.dead.iter().copied().collect();
        d.sort_unstable();
        d
    }

    /// The edge tables: `(name, source vertex table, destination vertex
    /// table)`.
    pub fn edge_tables(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.tables
            .iter()
            .map(|t| (t.name.as_str(), t.source.as_str(), t.destination.as_str()))
    }

    /// The index of the edge table `name`.
    pub fn edge_table(&self, name: &str) -> Result<usize> {
        self.tables
            .iter()
            .position(|t| t.name == name)
            .ok_or_else(|| invalid!("the graph has no edge table {name:?}"))
    }

    /// Whether every edge of `table` can be followed in `dir` without a
    /// scan: the base stores that adjacency.
    pub fn has_direction(&self, table: usize, dir: Direction) -> bool {
        let kind = match dir {
            Direction::Out => AdjKind::Out,
            Direction::In => AdjKind::In,
        };
        self.tables[table].in_segment[0].is_some_and(|t| self.segments[0].has_adjacency(t, kind))
    }

    /// The segment that introduced `node`.
    fn segment_of(&self, node: u32) -> Result<&Segment> {
        let i = self.segments.partition_point(|s| s.nodes_end() <= node);
        self.segments
            .get(i)
            .ok_or_else(|| invalid!("node {node} is outside the graph's {} ids", self.n_nodes))
    }

    /// The vertex table of `node`.
    pub fn table_of(&self, node: u32) -> Result<&str> {
        self.segment_of(node)?
            .table_of(node)
            .ok_or_else(|| corrupt!("node {node} is in no node group"))
    }

    /// The index of edge column `name` of edge table `table` in the base.
    pub fn edge_column(&self, table: usize, name: &str) -> Option<usize> {
        let ti = self.tables.get(table)?.in_segment[0]?;
        self.segments[0].edge_column(ti, name)
    }

    /// Append `v`'s neighbours over edge table `table` in direction `dir`
    /// to `out`, ascending, a neighbour once per parallel edge. A dead node
    /// has none.
    pub fn neighbors(
        &self,
        ctx: &Ctx<'_>,
        table: usize,
        dir: Direction,
        v: u32,
        out: &mut Vec<u32>,
    ) -> Result<Step<()>> {
        if v >= self.n_nodes {
            return Err(invalid!(
                "node {v} is outside the graph's {} ids",
                self.n_nodes
            ));
        }
        let t = self
            .tables
            .get(table)
            .ok_or_else(|| invalid!("no edge table {table}"))?;
        if self.dead.contains(&v) {
            return Ok(Step::Ready(()));
        }
        let (add_kind, del_kind) = match dir {
            Direction::Out => (AdjKind::Out, AdjKind::DelOut),
            Direction::In => (AdjKind::In, AdjKind::DelIn),
        };
        // Ask every segment for its part before giving up on any, so that
        // all of it is fetched in one round.
        let mut pending = false;
        let mut parts: Vec<(Vec<u32>, Vec<u32>)> = Vec::with_capacity(self.segments.len());
        for (s, ti) in self.segments.iter().zip(&t.in_segment) {
            let (mut add, mut del) = (Vec::new(), Vec::new());
            if let Some(ti) = *ti {
                if v < s.nodes_end() {
                    pending |= s.neighbors(ctx, ti, add_kind, v, &mut add)? == Step::Pending;
                    if s.meta().kind == SegmentKind::Delta {
                        pending |= s.neighbors(ctx, ti, del_kind, v, &mut del)? == Step::Pending;
                    }
                }
            }
            parts.push((add, del));
        }
        if pending {
            return Ok(Step::Pending);
        }
        let mut cur: Vec<u32> = Vec::new();
        let mut next: Vec<u32> = Vec::new();
        for (add, del) in &parts {
            if add.is_empty() && del.is_empty() {
                continue;
            }
            apply(&cur, del, add, &mut next);
            std::mem::swap(&mut cur, &mut next);
        }
        if self.dead.is_empty() {
            out.extend_from_slice(&cur);
        } else {
            out.extend(cur.iter().filter(|u| !self.dead.contains(u)));
        }
        Ok(Step::Ready(()))
    }

    /// The live nodes `key` of vertex table `table` may be, from every
    /// segment's key index at once. For an integer key this is its node or
    /// nothing; for a byte-string key, confirm with [`View::key_is`].
    pub fn candidates(
        &self,
        ctx: &Ctx<'_>,
        table: &str,
        key: KeyRef<'_>,
    ) -> Result<Step<Vec<u32>>> {
        let mut out = Vec::new();
        let mut pending = false;
        for s in &self.segments {
            match s.candidates(ctx, table, key)? {
                Step::Ready(c) => out.extend(c.into_iter().filter(|v| !self.dead.contains(v))),
                Step::Pending => pending = true,
            }
        }
        Ok(if pending {
            Step::Pending
        } else {
            Step::Ready(out)
        })
    }

    /// Whether `node`'s key is `key`.
    pub fn key_is(&self, ctx: &Ctx<'_>, node: u32, key: KeyRef<'_>) -> Result<Step<bool>> {
        self.segment_of(node)?.key_is(ctx, node, key)
    }

    /// The node of `key` in vertex table `table`, if it is a live node.
    pub fn lookup(&self, ctx: &Ctx<'_>, table: &str, key: KeyRef<'_>) -> Result<Step<Option<u32>>> {
        let cands = match self.candidates(ctx, table, key)? {
            Step::Ready(c) => c,
            Step::Pending => return Ok(Step::Pending),
        };
        if matches!(key, KeyRef::Int(_)) {
            return Ok(Step::Ready(cands.into_iter().max()));
        }
        let mut found = None;
        let mut pending = false;
        for c in cands {
            match self.key_is(ctx, c, key)? {
                Step::Ready(true) => found = found.max(Some(c)),
                Step::Ready(false) => {}
                Step::Pending => pending = true,
            }
        }
        Ok(if pending {
            Step::Pending
        } else {
            Step::Ready(found)
        })
    }

    /// Append the keys of `nodes` to `out`: one batch, one round.
    pub fn keys_of(&self, ctx: &Ctx<'_>, nodes: &[u32], out: &mut Vec<Key>) -> Result<Step<()>> {
        // As everywhere: nothing is appended until all of it is in hand.
        let mut keys = Vec::with_capacity(nodes.len());
        let mut pending = false;
        for &v in nodes {
            let s = self.segment_of(v)?;
            match s.with_key(ctx, v, |k| k.map(|k| k.to_owned()))? {
                Step::Ready(Some(k)) => keys.push(k),
                Step::Ready(None) => return Err(corrupt!("node {v} is in no node group")),
                Step::Pending => pending = true,
            }
        }
        if pending {
            return Ok(Step::Pending);
        }
        out.append(&mut keys);
        Ok(Step::Ready(()))
    }

    /// Append the values of `nodes` in the base's column `column` to `out`.
    /// A node newer than the base has no value: `NaN`.
    pub fn values_of(
        &self,
        ctx: &Ctx<'_>,
        column: usize,
        nodes: &[u32],
        out: &mut Vec<f64>,
    ) -> Result<Step<()>> {
        let base = &self.segments[0];
        let mut values = Vec::with_capacity(nodes.len());
        let mut pending = false;
        for &v in nodes {
            if v >= base.nodes_end() {
                values.push(f64::NAN);
                continue;
            }
            match base.value(ctx, column, v)? {
                Step::Ready(x) => values.push(x),
                Step::Pending => pending = true,
            }
        }
        if pending {
            return Ok(Step::Pending);
        }
        out.append(&mut values);
        Ok(Step::Ready(()))
    }

    /// The node of `key`, its neighbours, and optionally their keys and
    /// their values in a column of the base: the "who does alice follow,
    /// with their names and PageRank" read.
    ///
    /// Three dependent steps, so three rounds cold: the key's bucket; the
    /// node's adjacency pages (and, for a string key, the key page that
    /// confirms the match, in the same round); the neighbours' keys and
    /// values.
    pub fn one_hop(&self, ctx: &Ctx<'_>, q: &OneHopQuery<'_>) -> Result<Step<Option<OneHop>>> {
        let OneHopQuery {
            vertex_table,
            key,
            edge_table,
            dir,
            with_keys,
            column,
            edge_column,
        } = *q;
        let edge_table_in_base = match edge_column {
            None => None,
            Some(_) => {
                if dir != Direction::Out || self.segments.len() > 1 {
                    return Err(Error::Unsupported(
                        "edge columns are read out-bound from a base without deltas".into(),
                    ));
                }
                Some(
                    self.tables
                        .get(edge_table)
                        .and_then(|t| t.in_segment[0])
                        .ok_or_else(|| invalid!("no edge table {edge_table} in the base"))?,
                )
            }
        };
        let cands = match self.candidates(ctx, vertex_table, key)? {
            Step::Ready(c) => c,
            Step::Pending => return Ok(Step::Pending),
        };
        // Speculate: read every candidate's neighbours while confirming it.
        let mut pending = false;
        let mut hit: Option<(u32, Vec<u32>)> = None;
        for c in cands {
            let is = match key {
                KeyRef::Int(_) => Step::Ready(true),
                KeyRef::Bytes(_) => self.key_is(ctx, c, key)?,
            };
            let mut neighbors = Vec::new();
            let got = self.neighbors(ctx, edge_table, dir, c, &mut neighbors)?;
            match (is, got) {
                (Step::Ready(true), Step::Ready(())) => {
                    if hit.as_ref().is_none_or(|(n, _)| *n < c) {
                        hit = Some((c, neighbors));
                    }
                }
                (Step::Ready(false), _) => {}
                _ => pending = true,
            }
        }
        if pending {
            return Ok(Step::Pending);
        }
        let Some((node, neighbors)) = hit else {
            return Ok(Step::Ready(None));
        };
        let mut keys = Vec::new();
        let mut values = Vec::new();
        let mut edge_values = Vec::new();
        let mut pending = false;
        if let (Some(c), Some(ti)) = (edge_column, edge_table_in_base) {
            // The node's pages are in hand: its slots cost nothing more, and
            // its edge values go out with the neighbours' keys.
            let base = &self.segments[0];
            match base.edge_slots(ctx, ti, AdjKind::Out, node)? {
                Step::Ready(Some(slots)) => {
                    pending |=
                        base.edge_values(ctx, ti, c, slots, &mut edge_values)? == Step::Pending;
                }
                Step::Ready(None) => {}
                Step::Pending => pending = true,
            }
        }
        if with_keys {
            pending |= self.keys_of(ctx, &neighbors, &mut keys)? == Step::Pending;
        }
        if let Some(c) = column {
            pending |= self.values_of(ctx, c, &neighbors, &mut values)? == Step::Pending;
        }
        if pending {
            return Ok(Step::Pending);
        }
        Ok(Step::Ready(Some(OneHop {
            node,
            neighbors,
            keys,
            values,
            edge_values,
        })))
    }

    /// The nodes within `k` hops of `seeds`, level by level: `levels[0]` is
    /// the seeds, `levels[i]` the nodes first reached after `i` hops. Each
    /// level is one round: every page its frontier needs goes out together.
    /// Stops early, with what it has, once more than `max_nodes` nodes are
    /// reached.
    pub fn k_hop(
        &self,
        ctx: &Ctx<'_>,
        table: usize,
        dir: Direction,
        seeds: &[u32],
        k: u32,
        max_nodes: usize,
    ) -> Result<Step<Vec<Vec<u32>>>> {
        let mut seen: HashSet<u32> = seeds.iter().copied().collect();
        let mut first: Vec<u32> = seen.iter().copied().collect();
        first.sort_unstable();
        let mut levels = vec![first];
        let mut buf = Vec::new();
        for _ in 0..k {
            let frontier = levels.last().expect("at least the seeds");
            if frontier.is_empty() || seen.len() > max_nodes {
                break;
            }
            let mut pending = false;
            let mut next = Vec::new();
            for &v in frontier {
                buf.clear();
                match self.neighbors(ctx, table, dir, v, &mut buf)? {
                    Step::Ready(()) => {
                        for &u in &buf {
                            if seen.insert(u) {
                                next.push(u);
                            }
                        }
                    }
                    Step::Pending => pending = true,
                }
            }
            if pending {
                return Ok(Step::Pending);
            }
            next.sort_unstable();
            levels.push(next);
        }
        Ok(Step::Ready(levels))
    }
}

#[cfg(test)]
mod tests {
    use super::apply;

    #[test]
    fn deletes_apply_before_adds_on_multisets() {
        let mut out = Vec::new();
        apply(&[1, 3, 3, 7], &[3, 9], &[0, 3, 8], &mut out);
        assert_eq!(out, vec![0, 1, 3, 3, 7, 8]);
        apply(&[], &[5], &[5], &mut out);
        assert_eq!(out, vec![5]);
        apply(&[2, 2, 2], &[2, 2], &[], &mut out);
        assert_eq!(out, vec![2]);
        apply(&[4], &[4, 4], &[], &mut out);
        assert_eq!(out, Vec::<u32>::new());
    }
}
