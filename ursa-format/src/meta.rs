//! A segment's metadata: the JSON section (`META`) that says what the other
//! sections are.
//!
//! The section directory is physical (tag, offset, length, CRC). The
//! metadata is logical: which sections make up which adjacency, which key
//! column belongs to which vertex table. It names a section by its index in
//! the directory.
//!
//! ```json
//! {
//!   "format": "ursa-graph-index",
//!   "kind": "base",
//!   "epoch": 0,
//!   "node_start": 0, "node_count": 34,
//!   "page_size": 32768, "order": "hot-community", "hot_nodes": 0,
//!   "groups": [
//!     {"table": "member", "first": 0, "count": 34, "key_type": "int64",
//!      "keys": {"section": 1}}
//!   ],
//!   "key_indexes": [
//!     {"table": "member", "key_type": "int64", "records": 2, "buckets": 3}
//!   ],
//!   "edge_tables": [
//!     {"name": "ties", "source": "member", "destination": "member",
//!      "out": {"codec": "varint-gap", "edges": 78,
//!              "pages": 4, "dir": 5, "root": 6, "dir_chunk": 4096},
//!      "in":  {"codec": "varint-gap", "edges": 78,
//!              "pages": 7, "dir": 8, "root": 9, "dir_chunk": 4096}}
//!   ],
//!   "columns": [{"name": "pagerank", "type": "f64", "section": 10, "topk": 11}],
//!   "dead": 12,
//!   "writer": "ursa-format 0.16.0-dev",
//!   "properties": {}
//! }
//! ```
//!
//! A reader ignores members it does not know. A string key column is
//! `"keys": {"pages": …, "dir": …, "root": …, "dir_chunk": …}`.

use serde_json::{json, Map, Value};

use crate::error::{corrupt, Error, Result};
use crate::keys::KeyType;

/// The `format` member of every segment's metadata.
pub const FORMAT: &str = "ursa-graph-index";
/// The one adjacency codec of format version 1 (see [`crate::varint`]).
pub const CODEC_VARINT_GAP: &str = "varint-gap";

/// Whether a segment is a whole graph or a change to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentKind {
    /// Every node and edge of a graph.
    Base,
    /// New nodes, added and deleted edges, and deleted nodes, to apply on
    /// top of a base and the deltas before it.
    Delta,
}

/// The sections of a paged section, by directory index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PagedMeta {
    pub pages: u32,
    pub dir: u32,
    pub root: u32,
    pub dir_chunk: u32,
}

/// Where a group's keys are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStore {
    /// A fixed-width section, one `i64` a node.
    Fixed(u32),
    /// A paged section, a byte string a node.
    Paged(PagedMeta),
}

/// A run of consecutive node ids that belong to one vertex table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMeta {
    pub table: String,
    pub first: u32,
    pub count: u32,
    pub key_type: KeyType,
    pub keys: KeyStore,
}

/// A vertex table's key index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyIndexMeta {
    pub table: String,
    pub key_type: KeyType,
    pub records: u32,
    pub buckets: u32,
}

/// One adjacency: an edge table in one direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdjMeta {
    pub paged: PagedMeta,
    pub edges: u64,
}

/// An edge table's adjacencies. In a base, `out` and `in_` are the graph.
/// In a delta they are the edges added, and `del_out` and `del_in` the
/// edges deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeTableMeta {
    pub name: String,
    pub source: String,
    pub destination: String,
    pub out: Option<AdjMeta>,
    pub in_: Option<AdjMeta>,
    pub del_out: Option<AdjMeta>,
    pub del_in: Option<AdjMeta>,
    /// Edge columns: one value an edge, in the out-adjacency's slot order
    /// (a base only). `topk` is always `None`.
    pub columns: Vec<ColumnMeta>,
}

/// The type of a node column's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColType {
    U32,
    U64,
    I64,
    F32,
    F64,
}

impl ColType {
    /// The bytes a value takes.
    pub fn width(self) -> u32 {
        match self {
            ColType::U32 | ColType::F32 => 4,
            ColType::U64 | ColType::I64 | ColType::F64 => 8,
        }
    }

    /// The name the metadata uses.
    pub fn name(self) -> &'static str {
        match self {
            ColType::U32 => "u32",
            ColType::U64 => "u64",
            ColType::I64 => "i64",
            ColType::F32 => "f32",
            ColType::F64 => "f64",
        }
    }

    fn parse(name: &str) -> Option<ColType> {
        Some(match name {
            "u32" => ColType::U32,
            "u64" => ColType::U64,
            "i64" => ColType::I64,
            "f32" => ColType::F32,
            "f64" => ColType::F64,
            _ => return None,
        })
    }
}

/// A node column: one fixed-width value a node id, over the whole id space
/// of a base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnMeta {
    pub name: String,
    pub ty: ColType,
    pub section: u32,
    /// The column's top-k list, if it has one.
    pub topk: Option<u32>,
}

/// A segment's metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub kind: SegmentKind,
    /// The id epoch: node ids mean the same node in every segment of one
    /// epoch.
    pub epoch: u32,
    /// The first node id this segment introduces (0 for a base).
    pub node_start: u32,
    /// How many node ids it introduces.
    pub node_count: u32,
    pub page_size: u32,
    /// The name of the node order, for people; no reader depends on it.
    pub order: String,
    /// Nodes `0..hot_nodes` are the ones read most: a reader may prefetch
    /// that prefix of a column.
    pub hot_nodes: u32,
    pub groups: Vec<GroupMeta>,
    pub key_indexes: Vec<KeyIndexMeta>,
    pub edge_tables: Vec<EdgeTableMeta>,
    pub columns: Vec<ColumnMeta>,
    /// The section of dead node ids: in a base, the ids that are not nodes
    /// any more; in a delta, the nodes it deletes.
    pub dead: Option<u32>,
    pub writer: String,
    /// Free-form: the source binding and the graph's definition.
    pub properties: Value,
}

fn column_json(c: &ColumnMeta) -> Value {
    let mut m = Map::new();
    m.insert("name".into(), json!(c.name));
    m.insert("type".into(), json!(c.ty.name()));
    m.insert("section".into(), json!(c.section));
    if let Some(t) = c.topk {
        m.insert("topk".into(), json!(t));
    }
    Value::Object(m)
}

/// The `columns` member of `m`: node columns of a segment, or edge columns
/// of an edge table.
fn columns_of(m: &Map<String, Value>) -> Result<Vec<ColumnMeta>> {
    let mut columns = Vec::new();
    for c in arr_of(m, "columns")? {
        let c = obj(c, "a column")?;
        let ty = str_of(c, "type")?;
        columns.push(ColumnMeta {
            name: str_of(c, "name")?.to_string(),
            ty: ColType::parse(ty)
                .ok_or_else(|| Error::Unsupported(format!("column type {ty:?}")))?,
            section: u32_of(c, "section")?,
            topk: opt_u32(c, "topk")?,
        });
    }
    Ok(columns)
}

fn paged_json(p: &PagedMeta, into: &mut Map<String, Value>) {
    into.insert("pages".into(), json!(p.pages));
    into.insert("dir".into(), json!(p.dir));
    into.insert("root".into(), json!(p.root));
    into.insert("dir_chunk".into(), json!(p.dir_chunk));
}

fn adj_json(a: &AdjMeta) -> Value {
    let mut m = Map::new();
    m.insert("codec".into(), json!(CODEC_VARINT_GAP));
    m.insert("edges".into(), json!(a.edges));
    paged_json(&a.paged, &mut m);
    Value::Object(m)
}

impl Meta {
    /// The metadata as JSON bytes.
    pub fn encode(&self) -> Vec<u8> {
        let groups: Vec<Value> = self
            .groups
            .iter()
            .map(|g| {
                let keys = match &g.keys {
                    KeyStore::Fixed(s) => json!({ "section": s }),
                    KeyStore::Paged(p) => {
                        let mut m = Map::new();
                        paged_json(p, &mut m);
                        Value::Object(m)
                    }
                };
                json!({
                    "table": g.table, "first": g.first, "count": g.count,
                    "key_type": g.key_type.name(), "keys": keys,
                })
            })
            .collect();
        let key_indexes: Vec<Value> = self
            .key_indexes
            .iter()
            .map(|k| {
                json!({
                    "table": k.table, "key_type": k.key_type.name(),
                    "records": k.records, "buckets": k.buckets,
                })
            })
            .collect();
        let edge_tables: Vec<Value> = self
            .edge_tables
            .iter()
            .map(|e| {
                let mut m = Map::new();
                m.insert("name".into(), json!(e.name));
                m.insert("source".into(), json!(e.source));
                m.insert("destination".into(), json!(e.destination));
                for (name, adj) in [
                    ("out", &e.out),
                    ("in", &e.in_),
                    ("del_out", &e.del_out),
                    ("del_in", &e.del_in),
                ] {
                    if let Some(a) = adj {
                        m.insert(name.into(), adj_json(a));
                    }
                }
                if !e.columns.is_empty() {
                    m.insert(
                        "columns".into(),
                        Value::Array(e.columns.iter().map(column_json).collect()),
                    );
                }
                Value::Object(m)
            })
            .collect();
        let columns: Vec<Value> = self.columns.iter().map(column_json).collect();
        let mut m = Map::new();
        m.insert("format".into(), json!(FORMAT));
        m.insert(
            "kind".into(),
            json!(match self.kind {
                SegmentKind::Base => "base",
                SegmentKind::Delta => "delta",
            }),
        );
        m.insert("epoch".into(), json!(self.epoch));
        m.insert("node_start".into(), json!(self.node_start));
        m.insert("node_count".into(), json!(self.node_count));
        m.insert("page_size".into(), json!(self.page_size));
        m.insert("order".into(), json!(self.order));
        m.insert("hot_nodes".into(), json!(self.hot_nodes));
        m.insert("groups".into(), Value::Array(groups));
        m.insert("key_indexes".into(), Value::Array(key_indexes));
        m.insert("edge_tables".into(), Value::Array(edge_tables));
        m.insert("columns".into(), Value::Array(columns));
        if let Some(d) = self.dead {
            m.insert("dead".into(), json!(d));
        }
        m.insert("writer".into(), json!(self.writer));
        m.insert("properties".into(), self.properties.clone());
        // serde_json keeps members in key order (no `preserve_order`), so
        // the bytes are a function of the metadata.
        serde_json::to_vec(&Value::Object(m)).expect("JSON values always serialize")
    }

    /// Parse metadata JSON. Members this reader does not know are ignored;
    /// a codec it does not know is [`Error::Unsupported`].
    pub fn decode(bytes: &[u8]) -> Result<Meta> {
        let v: Value =
            serde_json::from_slice(bytes).map_err(|e| corrupt!("the metadata is not JSON: {e}"))?;
        let m = v
            .as_object()
            .ok_or_else(|| corrupt!("the metadata is not a JSON object"))?;
        if str_of(m, "format")? != FORMAT {
            return Err(corrupt!("the metadata's format is not {FORMAT:?}"));
        }
        let kind = match str_of(m, "kind")? {
            "base" => SegmentKind::Base,
            "delta" => SegmentKind::Delta,
            other => return Err(Error::Unsupported(format!("segment kind {other:?}"))),
        };
        let mut groups = Vec::new();
        for g in arr_of(m, "groups")? {
            let g = obj(g, "a group")?;
            let key_type = key_type_of(g)?;
            let keys = obj(g.get("keys").unwrap_or(&Value::Null), "a group's keys")?;
            let keys = match keys.get("section") {
                Some(_) => KeyStore::Fixed(u32_of(keys, "section")?),
                None => KeyStore::Paged(paged_of(keys)?),
            };
            match (&keys, key_type) {
                (KeyStore::Fixed(_), KeyType::Int64) | (KeyStore::Paged(_), KeyType::Bytes) => {}
                _ => {
                    return Err(corrupt!(
                        "a group whose keys are not stored as their type is"
                    ))
                }
            }
            groups.push(GroupMeta {
                table: str_of(g, "table")?.to_string(),
                first: u32_of(g, "first")?,
                count: u32_of(g, "count")?,
                key_type,
                keys,
            });
        }
        let mut key_indexes = Vec::new();
        for k in arr_of(m, "key_indexes")? {
            let k = obj(k, "a key index")?;
            key_indexes.push(KeyIndexMeta {
                table: str_of(k, "table")?.to_string(),
                key_type: key_type_of(k)?,
                records: u32_of(k, "records")?,
                buckets: u32_of(k, "buckets")?,
            });
        }
        let mut edge_tables = Vec::new();
        for e in arr_of(m, "edge_tables")? {
            let e = obj(e, "an edge table")?;
            edge_tables.push(EdgeTableMeta {
                name: str_of(e, "name")?.to_string(),
                source: str_of(e, "source")?.to_string(),
                destination: str_of(e, "destination")?.to_string(),
                out: adj_of(e, "out")?,
                in_: adj_of(e, "in")?,
                del_out: adj_of(e, "del_out")?,
                del_in: adj_of(e, "del_in")?,
                columns: columns_of(e)?,
            });
        }
        let columns = columns_of(m)?;
        Ok(Meta {
            kind,
            epoch: u32_of(m, "epoch")?,
            node_start: u32_of(m, "node_start")?,
            node_count: u32_of(m, "node_count")?,
            page_size: u32_of(m, "page_size")?,
            order: m
                .get("order")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            hot_nodes: opt_u32(m, "hot_nodes")?.unwrap_or(0),
            groups,
            key_indexes,
            edge_tables,
            columns,
            dead: opt_u32(m, "dead")?,
            writer: m
                .get("writer")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            properties: m.get("properties").cloned().unwrap_or(Value::Null),
        })
    }
}

fn obj<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| corrupt!("the metadata's {what} is not an object"))
}

fn str_of<'a>(m: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    m.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| corrupt!("the metadata has no string {key:?}"))
}

fn u64_of(m: &Map<String, Value>, key: &str) -> Result<u64> {
    m.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| corrupt!("the metadata has no number {key:?}"))
}

fn u32_of(m: &Map<String, Value>, key: &str) -> Result<u32> {
    u32::try_from(u64_of(m, key)?).map_err(|_| corrupt!("the metadata's {key:?} is too large"))
}

fn opt_u32(m: &Map<String, Value>, key: &str) -> Result<Option<u32>> {
    match m.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => u32_of(m, key).map(Some),
    }
}

fn arr_of<'a>(m: &'a Map<String, Value>, key: &str) -> Result<&'a [Value]> {
    match m.get(key) {
        None => Ok(&[]),
        Some(v) => v
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| corrupt!("the metadata's {key:?} is not an array")),
    }
}

fn key_type_of(m: &Map<String, Value>) -> Result<KeyType> {
    let name = str_of(m, "key_type")?;
    KeyType::parse(name).ok_or_else(|| Error::Unsupported(format!("key type {name:?}")))
}

fn paged_of(m: &Map<String, Value>) -> Result<PagedMeta> {
    Ok(PagedMeta {
        pages: u32_of(m, "pages")?,
        dir: u32_of(m, "dir")?,
        root: u32_of(m, "root")?,
        dir_chunk: u32_of(m, "dir_chunk")?,
    })
}

fn adj_of(m: &Map<String, Value>, key: &str) -> Result<Option<AdjMeta>> {
    let Some(v) = m.get(key) else {
        return Ok(None);
    };
    let a = obj(v, "an adjacency")?;
    let codec = str_of(a, "codec")?;
    if codec != CODEC_VARINT_GAP {
        return Err(Error::Unsupported(format!("adjacency codec {codec:?}")));
    }
    Ok(Some(AdjMeta {
        paged: paged_of(a)?,
        edges: u64_of(a, "edges")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Meta {
        let paged = |at: u32| PagedMeta {
            pages: at,
            dir: at + 1,
            root: at + 2,
            dir_chunk: 4096,
        };
        Meta {
            kind: SegmentKind::Base,
            epoch: 3,
            node_start: 0,
            node_count: 34,
            page_size: 32768,
            order: "hot-community".into(),
            hot_nodes: 4,
            groups: vec![
                GroupMeta {
                    table: "member".into(),
                    first: 0,
                    count: 30,
                    key_type: KeyType::Int64,
                    keys: KeyStore::Fixed(1),
                },
                GroupMeta {
                    table: "club".into(),
                    first: 30,
                    count: 4,
                    key_type: KeyType::Bytes,
                    keys: KeyStore::Paged(paged(2)),
                },
            ],
            key_indexes: vec![KeyIndexMeta {
                table: "member".into(),
                key_type: KeyType::Int64,
                records: 5,
                buckets: 6,
            }],
            edge_tables: vec![EdgeTableMeta {
                name: "ties".into(),
                source: "member".into(),
                destination: "member".into(),
                out: Some(AdjMeta {
                    paged: paged(7),
                    edges: 78,
                }),
                in_: None,
                del_out: None,
                del_in: Some(AdjMeta {
                    paged: paged(10),
                    edges: 2,
                }),
                columns: vec![ColumnMeta {
                    name: "weight".into(),
                    ty: ColType::F32,
                    section: 16,
                    topk: None,
                }],
            }],
            columns: vec![ColumnMeta {
                name: "pagerank".into(),
                ty: ColType::F64,
                section: 13,
                topk: Some(14),
            }],
            dead: Some(15),
            writer: "test".into(),
            properties: json!({"sources": [1, 2]}),
        }
    }

    #[test]
    fn metadata_round_trips() {
        let meta = sample();
        assert_eq!(Meta::decode(&meta.encode()).unwrap(), meta);
    }

    #[test]
    fn unknown_members_are_ignored_and_unknown_codecs_are_not() {
        let mut v: Value = serde_json::from_slice(&sample().encode()).unwrap();
        v["a_later_member"] = json!({"x": 1});
        assert_eq!(
            Meta::decode(&serde_json::to_vec(&v).unwrap()).unwrap(),
            sample()
        );
        v["edge_tables"][0]["out"]["codec"] = json!("elias-fano");
        assert!(matches!(
            Meta::decode(&serde_json::to_vec(&v).unwrap()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn malformed_metadata_is_an_error() {
        let good = sample().encode();
        for len in 0..good.len() {
            assert!(Meta::decode(&good[..len]).is_err());
        }
        assert!(Meta::decode(b"[]").is_err());
        assert!(Meta::decode(b"{\"format\": \"other\"}").is_err());
    }
}
