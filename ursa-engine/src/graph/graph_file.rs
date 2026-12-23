//! Graph files (Labs, `design/graph-index-format.md`): a graph's built
//! index, written to a file anyone can read by byte range, and read back in
//! place of a build.
//!
//! - `COPY GRAPH g TO 'g.ugi'` builds (or finds) `g`'s index as any
//!   algorithm over `g` would, and writes it with everything the engine's
//!   index holds: the edges, each edge's row in the edge plan, the rows that
//!   were dropped, the node ids, and the original node numbering of a
//!   relabelled index. It also records the index's key: the edge plan's
//!   fingerprint and the identity (size, modification time, ETag) of every
//!   file the graph reads.
//! - `COPY GRAPH g FROM 'g.ugi'` reads such a file and, if its key is the
//!   key `g` has now (the same definition over the same, unchanged files),
//!   holds it as `g`'s index for the session: every query and algorithm over
//!   `g` after it uses it, as if the session had built it. Properties,
//!   weights and filters are read from the graph's tables, as they always
//!   are; the file holds no properties.
//!
//! A path with a scheme (`s3://`, `https://`) is read and written through
//! the engine's object stores; any other is a local file.

use std::sync::Arc;

use datafusion::arrow::array::{RecordBatch, StringArray, UInt64Array};
use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::error::{DataFusionError, Result};
use datafusion::prelude::SessionContext;
use object_store::{ObjectStoreExt, PutPayload};
use serde_json::{json, Value};
use url::Url;
use ursa_format::bridge::{read_index, write_index, IndexParts};
use ursa_format::io::Session;
use ursa_format::segment::{OpenOptions, Segment};
use ursa_format::writer::WriteOptions;

use super::{FileIdentity, GraphIndex, IndexCache};

/// The names the file gives the graph's one vertex table and one edge table.
const VERTEX_TABLE: &str = "nodes";
const EDGE_TABLE: &str = "edges";

fn err(e: impl std::fmt::Display) -> DataFusionError {
    DataFusionError::Execution(e.to_string())
}

/// The physical plan of an algorithm over `graph`, under which its index is.
async fn plan_over(
    ctx: &SessionContext,
    graph: &str,
) -> Result<Arc<dyn datafusion::physical_plan::ExecutionPlan>> {
    let query = format!("SELECT id FROM degree(\"{}\")", graph.replace('"', "\"\""));
    ctx.sql(&query).await?.create_physical_plan().await
}

/// `graph`'s index key now, or why it has none.
async fn key_of(ctx: &SessionContext, graph: &str) -> Result<(String, Vec<FileIdentity>)> {
    let plan = plan_over(ctx, graph).await?;
    super::index_key_under(&plan, &ctx.task_ctx())
        .await?
        .flatten()
        .ok_or_else(|| {
            DataFusionError::Plan(format!(
                "graph {graph} reads something with no stable identity (a volatile function or \
                 an in-memory table), so its index cannot be written to or read from a file"
            ))
        })
}

fn key_json((fingerprint, files): &(String, Vec<FileIdentity>)) -> Value {
    json!({
        "fingerprint": fingerprint,
        "files": files.iter().map(|f| json!({
            "store": f.store, "location": f.location, "size": f.size,
            "modified": f.modified, "e_tag": f.e_tag,
        })).collect::<Vec<_>>(),
    })
}

fn key_from_json(v: &Value) -> Option<(String, Vec<FileIdentity>)> {
    let fingerprint = v.get("fingerprint")?.as_str()?.to_string();
    let files = v
        .get("files")?
        .as_array()?
        .iter()
        .map(|f| {
            Some(FileIdentity {
                store: f.get("store")?.as_str()?.to_string(),
                location: f.get("location")?.as_str()?.to_string(),
                size: f.get("size")?.as_u64()?,
                modified: f.get("modified")?.as_i64()?,
                e_tag: match f.get("e_tag")? {
                    Value::Null => None,
                    e => Some(e.as_str()?.to_string()),
                },
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some((fingerprint, files))
}

/// A remote path's URL, or `None` for a local file.
fn remote(path: &str) -> Result<Option<Url>> {
    match Url::parse(path) {
        Ok(url) if url.scheme().len() > 1 => Ok(Some(url)),
        _ => Ok(None),
    }
}

async fn write_bytes(path: &str, bytes: Vec<u8>) -> Result<()> {
    match remote(path)? {
        Some(url) => {
            let store = crate::stores::build_object_store(&url).await?;
            let location = object_store::path::Path::from_url_path(url.path()).map_err(err)?;
            store
                .put(&location, PutPayload::from(bytes))
                .await
                .map_err(err)?;
            Ok(())
        }
        None => std::fs::write(path, bytes).map_err(|e| err(format!("cannot write {path}: {e}"))),
    }
}

async fn read_bytes(path: &str) -> Result<Vec<u8>> {
    match remote(path)? {
        Some(url) => {
            let store = crate::stores::build_object_store(&url).await?;
            let location = object_store::path::Path::from_url_path(url.path()).map_err(err)?;
            let got = store.get(&location).await.map_err(err)?;
            Ok(got.bytes().await.map_err(err)?.to_vec())
        }
        None => std::fs::read(path).map_err(|e| err(format!("cannot read {path}: {e}"))),
    }
}

/// What a `COPY GRAPH` moved: one row.
fn summary(graph: &str, path: &str, index: &GraphIndex, bytes: u64) -> Result<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("graph", DataType::Utf8, false),
        Field::new("path", DataType::Utf8, false),
        Field::new("nodes", DataType::UInt64, false),
        Field::new("edges", DataType::UInt64, false),
        Field::new("bytes", DataType::UInt64, false),
    ]));
    Ok(RecordBatch::try_new(
        schema,
        vec![
            Arc::new(StringArray::from(vec![graph])),
            Arc::new(StringArray::from(vec![path])),
            Arc::new(UInt64Array::from(vec![index.topology.n_nodes() as u64])),
            Arc::new(UInt64Array::from(vec![index.topology.n_edges() as u64])),
            Arc::new(UInt64Array::from(vec![bytes])),
        ],
    )?)
}

/// `COPY GRAPH graph TO 'path'`: write `graph`'s index to a graph file.
pub async fn copy_to(ctx: &SessionContext, graph: &str, path: &str) -> Result<RecordBatch> {
    let key = key_of(ctx, graph).await?;
    let plan = plan_over(ctx, graph).await?;
    let index = super::index_under(&plan, &ctx.task_ctx())
        .await?
        .ok_or_else(|| err(format!("graph {graph} has no index")))?;
    let n_edges = index.topology.n_edges() as u64;
    let parts = IndexParts {
        topology: Arc::clone(&index.topology),
        ids: Arc::clone(&index.ids),
        n_rows: n_edges + index.n_dropped(),
        kept: index.kept_rows().cloned(),
        edge_columns: Vec::new(),
    };
    let opts = WriteOptions {
        properties: json!({ "graph": graph, "engine_key": key_json(&key) }),
        ..WriteOptions::default()
    };
    let bytes = crate::run_blocking(move || {
        write_index(&parts, VERTEX_TABLE, EDGE_TABLE, true, Vec::new(), &opts).map_err(err)
    })
    .await
    .map_err(err)??;
    let len = bytes.len() as u64;
    write_bytes(path, bytes).await?;
    summary(graph, path, &index, len)
}

/// `COPY GRAPH graph FROM 'path'`: hold the index in a graph file as
/// `graph`'s, if it was written from `graph` as it is now.
pub async fn copy_from(ctx: &SessionContext, graph: &str, path: &str) -> Result<RecordBatch> {
    let key = key_of(ctx, graph).await?;
    let bytes = read_bytes(path).await?;
    let len = bytes.len() as u64;
    let (index, stored) = crate::run_blocking(move || -> Result<_> {
        let mut session = Session::new();
        let file = session.add_whole(Arc::new(bytes));
        let segment = session
            .run(|c| Segment::open(c, file, &OpenOptions::default()))
            .map_err(|e| err(format!("{path}: {e}", path = "the graph file")))?;
        segment.verify_all(&session).map_err(err)?;
        let stored = segment
            .meta()
            .properties
            .get("engine_key")
            .and_then(key_from_json);
        let parts = read_index(&session, &segment, EDGE_TABLE).map_err(err)?;
        Ok((parts, stored))
    })
    .await
    .map_err(err)??;
    let Some(stored) = stored else {
        return Err(DataFusionError::Plan(format!(
            "{path} is not a graph file written by COPY GRAPH … TO"
        )));
    };
    if stored.0 != key.0 {
        return Err(DataFusionError::Plan(format!(
            "{path} was written from another definition of graph {graph} (or another graph); \
             write it again with COPY GRAPH {graph} TO '{path}'"
        )));
    }
    if stored.1 != key.1 {
        return Err(DataFusionError::Plan(format!(
            "{path} was written from other versions of graph {graph}'s files (a file changed, \
             was added or was removed since); write it again with COPY GRAPH {graph} TO '{path}'"
        )));
    }
    let n_dropped = index.n_rows - index.topology.n_edges() as u64;
    let graph_index =
        Arc::new(GraphIndex::new(index.topology, index.ids).with_dropped(n_dropped, index.kept));
    let cache = ctx
        .state()
        .config()
        .get_extension::<IndexCache>()
        .ok_or_else(|| err("this session keeps no graph indexes"))?;
    cache.insert(key, Arc::clone(&graph_index));
    summary(graph, path, &graph_index, len)
}
