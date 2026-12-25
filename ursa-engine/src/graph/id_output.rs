//! Node ids in results as views into the id store, or as dictionary keys
//! over it, in place of copied strings (URSA-78 spike, `ursa.id_output`).
//!
//! A per-node result's `id` column and a path search's node keys are, by
//! default, `Utf8` columns holding a copy of every id's bytes: on a graph
//! relabelled for locality (#172) a gather of every id, about 1.3 GB for a
//! per-node result over 40M 32-byte ids. Under `SET ursa.id_output = 'view'`
//! they are `Utf8View` columns of 16-byte views into the graph index's own id
//! buffer ([`ursa_core::id_map::string_views`]); under `'dictionary'` a
//! per-node result's `id` is a `Dictionary(UInt32, Utf8)` whose values are
//! the whole id store and whose keys are the nodes' numbers. The strings are
//! the same; only the column's type changes.
//!
//! None of these types depends on how long the ids are. A `Utf8` column (and
//! a dictionary's values) holds 2 GiB at most, so a result with more is given
//! in several batches (URSA-45, [`super::id_batches`]); views have no such
//! limit.
//!
//! The type is set after the query is planned, by [`IdOutputRule`], an
//! analyzer rule run before DataFusion's own: it gives the graph nodes their
//! new `id` type, recomputes the schema of every plan node above them, and
//! leaves it to type coercion, which runs next, to cast where an expression
//! mixes the new type with `Utf8` (a join on a vertex table's key, a
//! comparison with a literal). The relation planner is not touched: a
//! production version would set the type there, so that a `DataFrame`'s
//! schema before it runs says it too.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, FieldRef, Schema};
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TransformedResult};
use datafusion::common::{DFSchema, DFSchemaRef};
use datafusion::error::Result;
use datafusion::logical_expr::{Extension, LogicalPlan};
use datafusion::optimizer::AnalyzerRule;

use super::node::GraphAlgorithmNode;
use super::path_search::PathSearchNode;
use crate::options::IdOutput;

/// The type of a node id column of ids of `id_type`, under `output`: only
/// string ids change; a path's keys (`path`) are never a dictionary.
pub(crate) fn id_type(output: IdOutput, id_type: &DataType, path: bool) -> DataType {
    match (output, id_type) {
        (IdOutput::View, DataType::Utf8) => DataType::Utf8View,
        (IdOutput::Dictionary, DataType::Utf8) if !path => dictionary(),
        _ => id_type.clone(),
    }
}

/// The type of a per-node `id` column under `'dictionary'`.
pub(crate) fn dictionary() -> DataType {
    DataType::Dictionary(Box::new(DataType::UInt32), Box::new(DataType::Utf8))
}

/// `schema` with the columns `pick` chooses (by position and name) of type
/// `to`, or lists of it where they are lists; names, nullability, metadata
/// and qualifiers kept.
pub(crate) fn retyped(
    schema: &DFSchemaRef,
    to: &DataType,
    pick: impl Fn(usize, &str) -> bool,
) -> Result<DFSchemaRef> {
    let arrow = schema.as_arrow();
    let fields: Vec<FieldRef> = arrow
        .fields()
        .iter()
        .enumerate()
        .map(|(i, f)| {
            if !pick(i, f.name()) {
                return Arc::clone(f);
            }
            let ty = match f.data_type() {
                DataType::List(item) => {
                    DataType::List(Arc::new(Field::clone(item).with_data_type(to.clone())))
                }
                _ => to.clone(),
            };
            Arc::new(Field::clone(f).with_data_type(ty))
        })
        .collect();
    let qualifiers = (0..fields.len())
        .map(|i| schema.qualified_field(i).0.cloned())
        .collect();
    let arrow = Arc::new(Schema::new_with_metadata(fields, arrow.metadata().clone()));
    Ok(Arc::new(DFSchema::from_field_specific_qualified_schema(
        qualifiers, &arrow,
    )?))
}

/// The analyzer rule that gives graph results the session's
/// `ursa.id_output` (see the module docs). Nothing changes at the default.
#[derive(Debug)]
pub struct IdOutputRule;

impl AnalyzerRule for IdOutputRule {
    fn analyze(&self, plan: LogicalPlan, config: &ConfigOptions) -> Result<LogicalPlan> {
        let output = crate::options::id_output(config);
        if output == IdOutput::Utf8 {
            return Ok(plan);
        }
        plan.transform_up_with_subqueries(|node| retype(node, output))
            .data()
    }

    fn name(&self) -> &str {
        "ursa_id_output"
    }
}

/// `node` with its children already retyped: a graph node given `output`,
/// any other node's schema recomputed from its inputs'.
fn retype(node: LogicalPlan, output: IdOutput) -> Result<Transformed<LogicalPlan>> {
    if let LogicalPlan::Extension(ext) = &node {
        let any = ext.node.as_any();
        if let Some(n) = any.downcast_ref::<GraphAlgorithmNode>() {
            let n = n.clone().with_id_output(output)?;
            return Ok(Transformed::yes(LogicalPlan::Extension(Extension {
                node: Arc::new(n),
            })));
        }
        if let Some(n) = any.downcast_ref::<PathSearchNode>() {
            let n = n.clone().with_id_output(output)?;
            return Ok(Transformed::yes(LogicalPlan::Extension(Extension {
                node: Arc::new(n),
            })));
        }
    }
    let before = Arc::clone(node.schema());
    let node = node.recompute_schema()?;
    let changed = node.schema() != &before;
    Ok(Transformed::new_transformed(node, changed))
}
