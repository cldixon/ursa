//! The inputs that the calls of a `LATERAL` join have in common, planned once
//! (URSA-231).
//!
//! [`super::apply`] plans each call as a query of its own. Most of that plan
//! is the same from call to call: the graph's edges, their weights or times,
//! and its vertex keys, which no call reads once the session holds the index,
//! but which each call optimized, planned and fingerprinted again, for more
//! time than a small search takes. [`with_planned_inputs`] puts a [`Planned`]
//! in place of each of these: a leaf that holds the input's optimized plan,
//! its physical plan and its fingerprint.
//!
//! The input is taken out of the whole call's optimized plan, so it is the
//! very plan each call would come to, and has its fingerprint: the calls use
//! the index and the weights that other statements do.
//!
//! An input is left as it is if a run of its physical plan could not be
//! repeated or leave something behind for the next ([`can_be_shared`]), and
//! so is the whole call if it is not one graph function.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::common::{DFSchemaRef, ScalarValue};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::logical_expr::{Expr, Extension, LogicalPlan, UserDefinedLogicalNodeCore};
use datafusion::physical_plan::execution_plan::reset_plan_states;
use datafusion::physical_plan::ExecutionPlan;

use super::index;
use super::node::{GraphAlgorithmNode, GraphTraversalNode};

/// An input of a graph node that is planned already.
#[derive(Debug, Clone)]
pub(super) struct Planned {
    logical: Arc<LogicalPlan>,
    physical: Arc<dyn ExecutionPlan>,
    fingerprint: Option<String>,
}

impl Planned {
    fn of(plan: &LogicalPlan) -> Option<&Self> {
        match plan {
            LogicalPlan::Extension(Extension { node }) => node.as_any().downcast_ref(),
            _ => None,
        }
    }

    /// The physical plan, as one that has not run.
    pub(super) fn exec(&self) -> Result<Arc<dyn ExecutionPlan>> {
        reset_plan_states(Arc::clone(&self.physical))
    }
}

/// The plan of a graph node's input: what a [`Planned`] stands for.
pub(super) fn seen_through(input: &LogicalPlan) -> &LogicalPlan {
    Planned::of(input).map_or(input, |p| &p.logical)
}

/// [`index::fingerprint`] of a graph node's input.
pub(super) fn fingerprint(input: &LogicalPlan) -> Option<String> {
    match Planned::of(input) {
        Some(planned) => planned.fingerprint.clone(),
        None => index::fingerprint(input),
    }
}

impl PartialEq for Planned {
    fn eq(&self, other: &Self) -> bool {
        self.logical == other.logical
    }
}

impl Eq for Planned {}

impl Hash for Planned {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.logical.hash(state);
    }
}

impl PartialOrd for Planned {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.logical.partial_cmp(&other.logical)
    }
}

impl UserDefinedLogicalNodeCore for Planned {
    fn name(&self) -> &str {
        "Planned"
    }

    fn inputs(&self) -> Vec<&LogicalPlan> {
        Vec::new()
    }

    fn schema(&self) -> &DFSchemaRef {
        self.logical.schema()
    }

    fn expressions(&self) -> Vec<Expr> {
        Vec::new()
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Planned: {}", self.logical.display())
    }

    fn with_exprs_and_inputs(&self, exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        if !exprs.is_empty() || !inputs.is_empty() {
            return Err(DataFusionError::Internal(
                "Planned takes no expressions and no inputs".into(),
            ));
        }
        Ok(self.clone())
    }
}

/// `template`, the lateral side of a join, with the inputs of its graph
/// function that read nothing of the left side planned. `None` if there is
/// none to plan.
pub(super) async fn with_planned_inputs(
    template: &LogicalPlan,
    state: &SessionState,
) -> Result<Option<LogicalPlan>> {
    let Some(node) = graph_node(template) else {
        return Ok(None);
    };
    // As a call is optimized, but for the values, which no shared input has.
    let call = template
        .clone()
        .transform_up_with_subqueries(|plan| {
            plan.map_expressions(|e| {
                e.transform_up(|e| match e {
                    Expr::OuterReferenceColumn(field, _) => {
                        let null = ScalarValue::try_from(field.data_type())?;
                        Ok(Transformed::yes(Expr::Literal(null, None)))
                    }
                    other => Ok(Transformed::no(other)),
                })
            })
        })?
        .data;
    let optimized = state.optimize(&call)?;
    let Some(optimized) = graph_node(&optimized) else {
        return Ok(None);
    };
    let (before, after) = (node.node.inputs(), optimized.node.inputs());
    if before.len() != after.len() {
        return Ok(None);
    }
    let mut any = false;
    let mut inputs = Vec::with_capacity(before.len());
    for (before, after) in before.into_iter().zip(after) {
        if !can_be_shared(before) || !can_be_shared(after) {
            inputs.push(before.clone());
            continue;
        }
        any = true;
        let planned = Planned {
            logical: Arc::new(after.clone()),
            physical: state
                .query_planner()
                .create_physical_plan(after, state)
                .await?,
            fingerprint: index::fingerprint(after),
        };
        inputs.push(LogicalPlan::Extension(Extension {
            node: Arc::new(planned),
        }));
    }
    if !any {
        return Ok(None);
    }
    let shared = node
        .node
        .with_exprs_and_inputs(node.node.expressions(), inputs)?;
    let planned = template.clone().transform_down(|plan| match &plan {
        LogicalPlan::Extension(e) if is_graph_node(e) => {
            let node = Arc::clone(&shared);
            let node = LogicalPlan::Extension(Extension { node });
            Ok(Transformed::new(node, true, TreeNodeRecursion::Jump))
        }
        _ => Ok(Transformed::no(plan)),
    })?;
    Ok(Some(planned.data))
}

fn is_graph_node(e: &Extension) -> bool {
    let any = e.node.as_any();
    any.is::<GraphAlgorithmNode>() || any.is::<GraphTraversalNode>()
}

/// The graph function `plan` calls, if it is one alone.
fn graph_node(plan: &LogicalPlan) -> Option<Extension> {
    let mut found = Vec::new();
    let _ = plan.apply_with_subqueries(|node| {
        if let LogicalPlan::Extension(e) = node {
            if is_graph_node(e) {
                found.push(e.clone());
            }
        }
        Ok(TreeNodeRecursion::Continue)
    });
    match found.len() {
        1 => found.pop(),
        _ => None,
    }
}

/// Whether every call may run the one physical plan of `input`: it reads
/// nothing of the left side, gives the same rows each time, and is made only
/// of nodes that keep nothing from a run. (A join or a limit may pass a
/// filter down to a scan as it runs.)
fn can_be_shared(input: &LogicalPlan) -> bool {
    let mut all = true;
    let _ = input.apply(|node| {
        let plain = match node {
            LogicalPlan::TableScan(_)
            | LogicalPlan::Projection(_)
            | LogicalPlan::Filter(_)
            | LogicalPlan::SubqueryAlias(_)
            | LogicalPlan::Union(_)
            | LogicalPlan::Window(_)
            | LogicalPlan::EmptyRelation(_)
            | LogicalPlan::Values(_) => true,
            LogicalPlan::Sort(sort) => sort.fetch.is_none(),
            _ => false,
        };
        let expressions = node.expressions();
        let fixed = |e: &Expr| {
            let own = e.exists(|e| {
                Ok(e.is_volatile_node()
                    || matches!(
                        e,
                        Expr::OuterReferenceColumn(..)
                            | Expr::ScalarSubquery(_)
                            | Expr::InSubquery(_)
                            | Expr::Exists(_)
                    ))
            });
            !own.unwrap_or(true)
        };
        all = plain && expressions.iter().all(fixed);
        Ok(match all {
            true => TreeNodeRecursion::Continue,
            false => TreeNodeRecursion::Stop,
        })
    });
    all
}
