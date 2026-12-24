//! A vertex table's rows at the nodes a pattern reaches (URSA-79).
//!
//! A graph index built with a vertex table numbers its nodes by the table's
//! rows: the keys are interned first, in row order, before any edge
//! (`exec`'s `build_streamed`), and a key that repeats or is NULL is refused
//! (#411), so the node first numbered `i` is the table's row `i`. A relabel
//! (#172) renumbers the nodes and keeps that number
//! ([`ursa_core::Topology::original_id`]).
//!
//! So where the table is one Parquet file and a pattern reaches few of its
//! nodes, [`read`] reads those rows alone, with a row selection
//! ([`super::view::rows`]), in place of the whole table. The rows' keys are
//! read with them and must be the nodes asked for; if they are not, or the
//! file's row count is not the graph's node count, the table is read whole,
//! each row looked up by its key, as any other relation is.

use std::sync::Arc;

use datafusion::arrow::array::{RecordBatch, UInt32Array};
use datafusion::arrow::compute::take_record_batch;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::TaskContext;
use datafusion::physical_plan::ExecutionPlan;
use futures::StreamExt;
use rustc_hash::FxHashMap;

use super::in_order::InOrder;
use super::index::GraphIndex;
use super::pattern_expand::{NodeMap, Nodes, VertexLeaf, VertexRows};
use super::view::rows::selected_in;

/// Rows are read by number when they are at most one in this many of the
/// table's: past that a selection reads most of the file's pages anyway.
const ONE_IN: usize = 32;

/// Rows of a whole read looked up at a time, on every thread.
const LOOKUP_BATCHES: usize = 64;

/// The rows of `leaf`'s table at the nodes `needed`, in the table's order,
/// and how many of its rows were read for them.
pub(super) async fn read(
    leaf: &VertexLeaf,
    needed: Arc<Nodes>,
    index: &Arc<GraphIndex>,
    context: &Arc<TaskContext>,
) -> Result<(VertexRows, usize)> {
    if needed.list.is_empty() {
        return Ok((VertexRows::new(Vec::new(), &needed, index), 0));
    }
    if leaf.numbered {
        if let Some(found) = by_number(leaf, &needed, index, context).await? {
            let read = needed.list.len();
            return Ok((VertexRows::new(found, &needed, index), read));
        }
    }
    let mut read = 0;
    let key = leaf.key;
    let mut batches = InOrder::new(&leaf.plan, context);
    let mut found: Vec<Kept> = Vec::new();
    loop {
        let mut chunk = Vec::with_capacity(LOOKUP_BATCHES);
        while chunk.len() < LOOKUP_BATCHES {
            match batches.next().await {
                Some(batch) => {
                    let batch = batch?;
                    read += batch.num_rows();
                    chunk.push(batch);
                }
                None => break,
            }
        }
        let last = chunk.len() < LOOKUP_BATCHES;
        let (needed, index) = (Arc::clone(&needed), Arc::clone(index));
        let kept = crate::run_blocking(move || {
            let keep = |batch: RecordBatch| keep(batch, key, &needed, &index);
            #[cfg(not(target_arch = "wasm32"))]
            {
                use rayon::prelude::*;
                chunk.into_par_iter().map(keep).collect::<Result<Vec<_>>>()
            }
            #[cfg(target_arch = "wasm32")]
            chunk.into_iter().map(keep).collect::<Result<Vec<_>>>()
        })
        .await
        .map_err(|e| DataFusionError::Execution(format!("a vertex table's read failed: {e}")))??;
        found.extend(kept.into_iter().filter(|k| !k.nodes.is_empty()));
        if last {
            break;
        }
    }
    Ok((VertexRows::new(found, &needed, index), read))
}

/// The rows of a batch whose keys are nodes that are needed, and the nodes.
struct Kept {
    batch: RecordBatch,
    nodes: Vec<u32>,
}

fn keep(batch: RecordBatch, key: usize, needed: &Nodes, index: &GraphIndex) -> Result<Kept> {
    let dense = lookup(&batch, key, index)?;
    let (mut rows, mut nodes) = (Vec::new(), Vec::new());
    for (row, node) in dense.into_iter().enumerate() {
        if let Some(node) = node.filter(|&v| needed.at.get(v).is_some()) {
            rows.push(row as u32);
            nodes.push(node);
        }
    }
    let batch = match rows.len() == batch.num_rows() {
        true => batch,
        false => take_record_batch(&batch, &UInt32Array::from(rows))?,
    };
    Ok(Kept { batch, nodes })
}

fn lookup(batch: &RecordBatch, key: usize, index: &GraphIndex) -> Result<Vec<Option<u32>>> {
    index
        .ids
        .dense_from_array(batch.column(key).as_ref())
        .map_err(|e| DataFusionError::Execution(format!("in GRAPH_TABLE: {e}")))
}

/// The rows read by their numbers (see the module docs); `None` when the
/// table is to be read whole.
async fn by_number(
    leaf: &VertexLeaf,
    needed: &Nodes,
    index: &GraphIndex,
    context: &Arc<TaskContext>,
) -> Result<Option<Vec<Kept>>> {
    let total = index.ids.len();
    if needed.list.len().saturating_mul(ONE_IN) > total {
        return Ok(None);
    }
    let mut wanted: Vec<(u64, u32)> = needed
        .list
        .iter()
        .map(|&v| (u64::from(index.topology.original_id(v)), v))
        .collect();
    wanted.sort_unstable();
    let rows: Vec<u64> = wanted.iter().map(|&(row, _)| row).collect();
    let Some(plan) = selected_in(
        context.session_config(),
        &context.runtime_env(),
        &leaf.plan,
        &rows,
        Some(total),
    ) else {
        return Ok(None);
    };
    let plan: Arc<dyn ExecutionPlan> = plan;
    let mut stream = plan.execute(0, Arc::clone(context))?;
    let mut expected = wanted.into_iter().map(|(_, v)| v);
    let mut found = Vec::new();
    while let Some(batch) = stream.next().await {
        let batch = batch?;
        if batch.num_rows() == 0 {
            continue;
        }
        let nodes = lookup(&batch, leaf.key, index)?;
        // The rows asked for are the nodes', or the table is not the one
        // that numbered them.
        if !nodes.iter().all(|v| v.is_some() && *v == expected.next()) {
            return Ok(None);
        }
        found.push(Kept {
            batch,
            nodes: nodes.into_iter().flatten().collect(),
        });
    }
    Ok(expected.next().is_none().then_some(found))
}

impl VertexRows {
    fn new(found: Vec<Kept>, needed: &Nodes, index: &GraphIndex) -> Self {
        let mut rows = Self {
            batches: Vec::with_capacity(found.len()),
            nodes: Vec::new(),
            at: Vec::new(),
            first: NodeMap::new(needed.list.len(), index.ids.len()),
            several: FxHashMap::default(),
        };
        for (b, kept) in found.into_iter().enumerate() {
            for (r, node) in kept.nodes.into_iter().enumerate() {
                let row = rows.nodes.len() as u32;
                let (first, new) = rows.first.insert(node, row);
                if !new {
                    rows.several
                        .entry(node)
                        .or_insert_with(|| vec![first])
                        .push(row);
                }
                rows.nodes.push(node);
                rows.at.push((b as u32, r as u32));
            }
            rows.batches.push(kept.batch);
        }
        rows
    }
}
