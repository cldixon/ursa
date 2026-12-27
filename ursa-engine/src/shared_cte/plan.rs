//! Planning a query with shared CTEs: each is optimized and planned by
//! itself, once, and every reference to it reads that one plan.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use datafusion::catalog::Session;
use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::common::Column;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::execution::SessionStateBuilder;
use datafusion::logical_expr::physical_planning_context::PhysicalPlanningContext;
use datafusion::logical_expr::{Expr, LogicalPlan, LogicalPlanBuilder, UserDefinedLogicalNode};
use datafusion::physical_plan::ExecutionPlan;
use datafusion::physical_planner::{DefaultPhysicalPlanner, ExtensionPlanner, PhysicalPlanner};

use super::exec::{Evaluation, SharedCteExec};
use super::node::{holds_shared, sealed, SharedCte};
use crate::graph::{in_own_order, GraphApplyNode};
use crate::planner_fixes::{partly_read_rules, with_union_schemas};

type Planner = Arc<dyn ExtensionPlanner + Send + Sync>;

/// The physical plan of `plan`, an optimized query, with `planner` for the
/// nodes that are not DataFusion's.
pub(crate) async fn create_physical_plan(
    plan: LogicalPlan,
    session: &dyn Session,
    planner: Planner,
) -> Result<Arc<dyn ExecutionPlan>> {
    let plan = with_union_schemas(plan)?;
    if !holds_shared(&plan) {
        return DefaultPhysicalPlanner::with_extension_planners(vec![planner])
            .create_physical_plan(&plan, session)
            .await;
    }
    let state = session
        .as_any()
        .downcast_ref::<SessionState>()
        .ok_or_else(|| internal("a shared CTE needs a session state"))?;
    // The CTEs of the query around this one, if it is a graph call made for
    // each row of a `LATERAL` join.
    let around = state.config().get_extension::<Evaluations>();
    let mut evaluations = around.map_or_else(HashMap::new, |around| around.0.clone());
    let (plan, ctes) = parted(sealed(plan)?, state, evaluations.keys().copied().collect())?;
    for cte in ctes {
        let readers = SharedCtePlanner(evaluations.clone());
        // A CTE's readers may leave some of its partitions unread.
        let within = SessionStateBuilder::new_from_existing(knowing(state, &evaluations))
            .with_physical_optimizer_rules(partly_read_rules(state.physical_optimizers()))
            .build();
        let input = DefaultPhysicalPlanner::with_extension_planners(vec![
            Arc::clone(&planner),
            Arc::new(readers),
        ])
        .create_physical_plan(&cte.query, &within)
        .await?;
        let evaluation = match in_own_order(&input)? {
            Some(input) => Evaluation::new(cte.name, input, true),
            None => Evaluation::new(cte.name, input, false),
        };
        evaluations.insert(cte.id, Arc::new(evaluation));
    }
    let state = knowing(state, &evaluations);
    DefaultPhysicalPlanner::with_extension_planners(vec![
        planner,
        Arc::new(SharedCtePlanner(evaluations)),
    ])
    .create_physical_plan(&plan, &state)
    .await
}

/// The evaluations a query planned within another may read, by CTE: a graph
/// call in a `LATERAL` join is planned as its query runs, for each row.
struct Evaluations(HashMap<u64, Arc<Evaluation>>);

/// `state`, for plans that may make such calls, with `evaluations`.
fn knowing(state: &SessionState, evaluations: &HashMap<u64, Arc<Evaluation>>) -> SessionState {
    let mut state = state.clone();
    let known = Arc::new(Evaluations(evaluations.clone()));
    state.config_mut().set_extension(known);
    state
}

/// Plans each reference to a shared CTE, by its id, over the one evaluation.
struct SharedCtePlanner(HashMap<u64, Arc<Evaluation>>);

#[async_trait]
impl ExtensionPlanner for SharedCtePlanner {
    async fn plan_extension(
        &self,
        _planner: &dyn PhysicalPlanner,
        node: &dyn UserDefinedLogicalNode,
        _logical_inputs: &[&LogicalPlan],
        _physical_inputs: &[Arc<dyn ExecutionPlan>],
        _session: &dyn Session,
        _context: &PhysicalPlanningContext,
    ) -> Result<Option<Arc<dyn ExecutionPlan>>> {
        let Some(node) = node.as_any().downcast_ref::<SharedCte>() else {
            return Ok(None);
        };
        let evaluation = self
            .0
            .get(&node.id)
            .ok_or_else(|| internal("a shared CTE was not planned before its readers"))?;
        Ok(Some(Arc::new(SharedCteExec::new(
            Arc::clone(evaluation),
            node.readers,
            node.shown,
        ))))
    }
}

/// A shared CTE to be planned: its query, optimized.
struct Cte {
    id: u64,
    name: String,
    query: LogicalPlan,
}

/// `plan` (sealed) and its shared CTEs, each optimized for the columns that
/// its readers use between them, a CTE after those it reads. The readers are
/// counted, and one of each CTE's chosen to be drawn over its plan. Those of
/// `known` are planned already.
fn parted(
    plan: LogicalPlan,
    state: &SessionState,
    mut known: Vec<u64>,
) -> Result<(LogicalPlan, Vec<Cte>)> {
    let mut inside_out = Vec::new();
    visit(&plan, state, &mut known, &mut inside_out)?;
    let mut plan = plan;
    let mut ctes: Vec<Cte> = Vec::new();
    // From the outside in: a CTE's readers are in the query and in the CTEs
    // before it.
    for cte in inside_out.into_iter().rev() {
        let mut used = Used::default();
        look(&plan, cte.id, None, &mut used)?;
        for outer in &ctes {
            look(&outer.query, cte.id, None, &mut used)?;
        }
        if used.readers == 0 {
            // The optimizer has dropped every reference.
            continue;
        }
        let all = cte.schema.fields().len();
        // A batch without columns is a corner case for every operator.
        if used.columns.is_empty() && all > 0 {
            used.columns.insert(0);
        }
        let kept = (used.columns.len() < all).then_some(used.columns);
        let query = match &kept {
            None => cte.input.as_ref().clone(),
            Some(columns) => LogicalPlanBuilder::from(cte.input.as_ref().clone())
                .project(
                    columns
                        .iter()
                        .map(|&i| Expr::Column(Column::from(cte.schema.qualified_field(i)))),
                )?
                .build()?,
        };
        let schema = Arc::clone(query.schema());
        let query = with_union_schemas(state.optimizer().optimize(query, state, |_, _| {})?)?;
        let mut reader = SharedCte {
            schema,
            readers: used.readers,
            shown: true,
            ..cte
        };
        plan = put(plan, &mut reader)?.data;
        for outer in &mut ctes {
            let query = std::mem::take(&mut outer.query);
            outer.query = put(query, &mut reader)?.data;
        }
        ctes.push(Cte {
            id: reader.id,
            name: reader.name,
            query,
        });
    }
    ctes.reverse();
    Ok((plan, ctes))
}

/// Add each shared CTE that `plan` reads to `found`, after those it reads
/// itself, unless it is among `seen`.
fn visit(
    plan: &LogicalPlan,
    state: &SessionState,
    seen: &mut Vec<u64>,
    found: &mut Vec<SharedCte>,
) -> Result<()> {
    let mut visited = Ok(());
    plan.apply_with_subqueries(|node| {
        if let Some(cte) = SharedCte::of(node) {
            if !seen.contains(&cte.id) {
                seen.push(cte.id);
                visited = analyzed(cte, state).and_then(|cte| {
                    visit(&cte.input, state, seen, found)?;
                    found.push(cte);
                    Ok(())
                });
            }
        } else if let Some(apply) = GraphApplyNode::of(node) {
            visited = visit(&apply.template, state, seen, found);
        }
        Ok(match visited {
            Ok(()) => TreeNodeRecursion::Continue,
            Err(_) => TreeNodeRecursion::Stop,
        })
    })?;
    visited
}

/// `cte` as the analyzer leaves it, which has not seen all of a graph call
/// in a `LATERAL` join.
fn analyzed(cte: &SharedCte, state: &SessionState) -> Result<SharedCte> {
    if cte.sealed {
        return Ok(cte.clone());
    }
    let plan = cte.clone().into_plan();
    let options = state.config_options();
    let plan = state
        .analyzer()
        .execute_and_check(plan, options, |_, _| {})?;
    SharedCte::of(&plan)
        .filter(|cte| cte.sealed)
        .cloned()
        .ok_or_else(|| internal("a shared CTE was not sealed"))
}

/// What the readers of one CTE use of it.
#[derive(Default)]
struct Used {
    readers: usize,
    columns: BTreeSet<usize>,
}

/// Find the readers of `cte` in `plan`, of whose columns `asked` are used
/// (`None`: all).
fn look(
    plan: &LogicalPlan,
    cte: u64,
    asked: Option<BTreeSet<usize>>,
    used: &mut Used,
) -> Result<()> {
    if let Some(reader) = SharedCte::of(plan) {
        if reader.id == cte {
            used.readers += 1;
            match asked {
                Some(columns) => used.columns.extend(columns),
                None => used.columns.extend(0..reader.schema.fields().len()),
            }
        }
        return Ok(());
    }
    if let Some(apply) = GraphApplyNode::of(plan) {
        // Planned later, by what its nodes say now: it may use any column.
        look(&apply.template, cte, None, used)?;
    }
    let below = match plan {
        LogicalPlan::Projection(_) | LogicalPlan::Aggregate(_) => columns_read(plan)?,
        LogicalPlan::Filter(_) => match (asked, columns_read(plan)?) {
            (Some(mut asked), Some(own)) => {
                asked.extend(own);
                Some(asked)
            }
            _ => None,
        },
        LogicalPlan::SubqueryAlias(_) => asked,
        _ => None,
    };
    let mut looked = Ok(());
    plan.apply_subqueries(|subquery| {
        looked = look(subquery, cte, None, used);
        Ok(match looked {
            Ok(()) => TreeNodeRecursion::Continue,
            Err(_) => TreeNodeRecursion::Stop,
        })
    })?;
    looked?;
    for input in plan.inputs() {
        look(input, cte, below.clone(), used)?;
    }
    Ok(())
}

/// The columns of its one input that `plan`'s expressions read, if they are
/// known: a subquery among them may read any.
fn columns_read(plan: &LogicalPlan) -> Result<Option<BTreeSet<usize>>> {
    let inputs = plan.inputs();
    let [input] = inputs[..] else {
        return Ok(None);
    };
    let mut subqueries = false;
    plan.apply_subqueries(|_| {
        subqueries = true;
        Ok(TreeNodeRecursion::Stop)
    })?;
    if subqueries {
        return Ok(None);
    }
    let exprs = plan.expressions();
    let columns = exprs.iter().flat_map(|expr| expr.column_refs());
    Ok(columns
        .map(|column| input.schema().maybe_index_of_column(column))
        .collect())
}

/// `plan` with `reader` in place of each reference to its CTE; the first is
/// the one shown. The nodes above take their schemas from it.
fn put(plan: LogicalPlan, reader: &mut SharedCte) -> Result<Transformed<LogicalPlan>> {
    if let Some(node) = SharedCte::of(&plan) {
        if node.id != reader.id {
            return Ok(Transformed::no(plan));
        }
        let node = reader.clone();
        reader.shown = false;
        return Ok(Transformed::yes(node.into_plan()));
    }
    let put = plan
        .map_subqueries(|subquery| put(subquery, reader))?
        .transform_sibling(|plan| plan.map_children(|input| put(input, reader)))?;
    if put.transformed {
        put.map_data(LogicalPlan::recompute_schema)
    } else {
        Ok(put)
    }
}

fn internal(message: &str) -> DataFusionError {
    DataFusionError::Internal(message.to_string())
}
