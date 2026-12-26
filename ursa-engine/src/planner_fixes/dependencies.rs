//! Functional dependencies corrected (URSA-219).
//!
//! A DataFusion schema says which columns determine which others: after
//! `GROUP BY g`, `g` determines every column, and each `g` is on one row. The
//! optimizer drops an `ORDER BY` or `GROUP BY` key the ones before it
//! determine, a `DISTINCT` of unique rows, and a join to a unique key.
//!
//! Three nodes claim too much:
//!
//! - **An aggregate over a join.** Grouped by `d.g, s.k`, where `d` is itself
//!   grouped by `g`, DataFusion finds that `d.g` determines `d`'s columns and
//!   concludes that it determines the whole result, `s.k` included, and even
//!   that it is unique.
//! - **`unnest`**, which repeats its input's rows but keeps its input's
//!   dependencies, unique keys included.
//! - **A scan of a table with a `UNIQUE` column that may be NULL**, which may
//!   be NULL on many rows. (DataFusion 56 corrects this one.)
//!
//! [`correct`] replaces those claims with what follows from the input. It
//! runs in two places. The SQL planner itself reads dependencies: it adds the
//! columns a `GROUP BY` key determines to the grouping, so that they can be
//! selected. [`CorrectRelations`] therefore corrects each relation in `FROM`
//! as it is planned. The optimizer's rules rebuild schemas as they go, so
//! [`CorrectDependencies`] runs again before each rule that reads them.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::Arc;

use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::common::{DFSchema, Dependency, FunctionalDependence, FunctionalDependencies};
use datafusion::error::Result;
use datafusion::logical_expr::logical_plan::{Aggregate, TableScan, Unnest};
use datafusion::logical_expr::planner::{
    PlannedRelation, RelationPlanner, RelationPlannerContext, RelationPlanning,
};
use datafusion::logical_expr::{Expr, LogicalPlan};
use datafusion::optimizer::{OptimizerConfig, OptimizerRule};
use datafusion::sql::sqlparser::ast::TableFactor;

/// The DataFusion rules that read functional dependencies.
pub(super) const READERS: [&str; 4] = [
    "replace_distinct_aggregate",
    "eliminate_join",
    "eliminate_duplicated_expr",
    "optimize_projections",
];

/// The optimizer rule that corrects a plan's functional dependencies.
#[derive(Debug)]
pub(super) struct CorrectDependencies;

impl OptimizerRule for CorrectDependencies {
    fn name(&self) -> &str {
        "correct_functional_dependencies"
    }

    fn supports_rewrite(&self) -> bool {
        true
    }

    fn rewrite(
        &self,
        plan: LogicalPlan,
        _config: &dyn OptimizerConfig,
    ) -> Result<Transformed<LogicalPlan>> {
        correct(plan)
    }
}

/// Corrects the functional dependencies of each subquery, CTE and view in
/// `FROM`, before the query around it is planned.
#[derive(Debug)]
pub(super) struct CorrectRelations;

thread_local! {
    /// Set while [`CorrectRelations`] asks for the relation it was given to
    /// be planned, so that it lets that relation through. Planning does not
    /// leave the thread.
    static LET_THROUGH: Cell<bool> = const { Cell::new(false) };
}

impl RelationPlanner for CorrectRelations {
    fn plan_relation(
        &self,
        relation: TableFactor,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<RelationPlanning> {
        let by_name = matches!(relation, TableFactor::Table { .. });
        let holds_a_plan = matches!(
            relation,
            TableFactor::Derived { .. } | TableFactor::Table { args: None, .. }
        );
        if !holds_a_plan || LET_THROUGH.replace(false) {
            return Ok(RelationPlanning::Original(Box::new(relation)));
        }
        LET_THROUGH.set(true);
        let plan = context.plan(relation);
        LET_THROUGH.set(false);
        let mut plan = plan?;
        if by_name {
            // A view's shared CTEs are this reference's own (URSA-233).
            plan = crate::shared_cte::freshened(plan)?;
        }
        // What a relation does not claim cannot mislead the query around it.
        let plan = if plan.schema().functional_dependencies().is_empty() {
            plan
        } else {
            correct(plan)?.data
        };
        // The alias is already applied.
        Ok(RelationPlanning::Planned(Box::new(PlannedRelation::new(
            plan, None,
        ))))
    }
}

/// `plan`, its subqueries' plans included, with every functional dependency
/// that does not hold replaced by what does.
pub(super) fn correct(plan: LogicalPlan) -> Result<Transformed<LogicalPlan>> {
    let mut wrong = false;
    plan.apply_with_subqueries(|node| {
        wrong = correction(node).is_some();
        Ok(if wrong {
            TreeNodeRecursion::Stop
        } else {
            TreeNodeRecursion::Continue
        })
    })?;
    if wrong {
        correct_from_below(plan)
    } else {
        Ok(Transformed::no(plan))
    }
}

/// [`correct`] for a plan known to need it: the inputs first, then each node
/// over a corrected input takes its schema from it again.
fn correct_from_below(plan: LogicalPlan) -> Result<Transformed<LogicalPlan>> {
    let below = plan
        .map_subqueries(correct_from_below)?
        .transform_sibling(|plan| plan.map_children(correct_from_below))?;
    let below = if below.transformed {
        below.map_data(LogicalPlan::recompute_schema)?
    } else {
        below
    };
    below.transform_data(|mut plan| {
        let Some(dependencies) = correction(&plan) else {
            return Ok(Transformed::no(plan));
        };
        if let LogicalPlan::Aggregate(Aggregate { schema, .. })
        | LogicalPlan::Unnest(Unnest { schema, .. })
        | LogicalPlan::TableScan(TableScan {
            projected_schema: schema,
            ..
        }) = &mut plan
        {
            let corrected = DFSchema::clone(schema).with_functional_dependencies(dependencies)?;
            *schema = Arc::new(corrected);
        }
        Ok(Transformed::yes(plan))
    })
}

/// The dependencies `node`'s schema should have, if it has others.
fn correction(node: &LogicalPlan) -> Option<FunctionalDependencies> {
    let (schema, dependencies) = match node {
        LogicalPlan::Aggregate(aggregate) => (&aggregate.schema, of_aggregate(aggregate)?),
        LogicalPlan::Unnest(unnest) => (&unnest.schema, of_unnest(unnest)?),
        LogicalPlan::TableScan(scan) => {
            let schema = &scan.projected_schema;
            (schema, of_scan(schema))
        }
        _ => return None,
    };
    (schema.functional_dependencies() != &dependencies).then_some(dependencies)
}

/// What holds of a table's rows: a key that may be NULL determines nothing
/// where it is, and `GROUP BY` and `ORDER BY` put all those rows together.
fn of_scan(schema: &DFSchema) -> FunctionalDependencies {
    let holds = |dependency: &&FunctionalDependence| {
        !dependency.nullable
            || (dependency.source_indices.iter()).all(|&i| !schema.field(i).is_nullable())
    };
    let known = schema.functional_dependencies();
    FunctionalDependencies::new(known.iter().filter(holds).cloned().collect())
}

/// What holds of an aggregate's rows. `None` leaves DataFusion's answer,
/// which is right for grouping sets and over an input without dependencies.
fn of_aggregate(aggregate: &Aggregate) -> Option<FunctionalDependencies> {
    let input = aggregate.input.schema();
    let known = input.functional_dependencies();
    let groups = &aggregate.group_expr;
    if known.is_empty() || groups.is_empty() || matches!(groups[..], [Expr::GroupingSet(_)]) {
        return None;
    }
    // The input column each group key is, unless it is computed.
    let keys: Vec<Option<usize>> = groups.iter().map(|key| column_index(key, input)).collect();
    let everything: Vec<usize> = (0..aggregate.schema.fields().len()).collect();
    let mut dependencies = Vec::new();
    let mut a_key_is_unique = false;
    for dependency in known.iter() {
        let Some(sources) = positions(&dependency.source_indices, &keys) else {
            continue;
        };
        let determined = determined_by(dependency, known, input.fields().len());
        let targets: Vec<usize> = (0..keys.len())
            .filter(|&i| keys[i].is_some_and(|column| determined.contains(&column)))
            .collect();
        // It determines every group key, so it is on one row, and determines
        // the aggregates too. Otherwise, only the keys it determines.
        let unique = targets.len() == keys.len();
        a_key_is_unique |= unique;
        let (targets, mode) = if unique {
            (everything.clone(), Dependency::Single)
        } else {
            (targets, Dependency::Multi)
        };
        dependencies
            .push(FunctionalDependence::new(sources, targets, dependency.nullable).with_mode(mode));
    }
    if !a_key_is_unique {
        let nullable = aggregate.schema.fields()[..keys.len()]
            .iter()
            .any(|field| field.is_nullable());
        dependencies.push(
            FunctionalDependence::new((0..keys.len()).collect(), everything, nullable)
                .with_mode(Dependency::Single),
        );
    }
    Some(FunctionalDependencies::new(dependencies))
}

/// What holds of an `unnest`'s rows: its input's dependencies between the
/// columns it repeats. No key is unique any more.
fn of_unnest(unnest: &Unnest) -> Option<FunctionalDependencies> {
    let input = unnest.input.schema();
    let known = input.functional_dependencies();
    if known.is_empty() {
        return None;
    }
    // The input column each output column repeats, unless it is unnested.
    let columns: Vec<Option<usize>> = unnest
        .dependency_indices
        .iter()
        .map(|&column| {
            let unnested = unnest.list_type_columns.iter().any(|(i, _)| *i == column)
                || unnest.struct_type_columns.contains(&column);
            (!unnested).then_some(column)
        })
        .collect();
    let dependencies = known
        .iter()
        .filter_map(|dependency| {
            let sources = positions(&dependency.source_indices, &columns)?;
            let determined = determined_by(dependency, known, input.fields().len());
            let targets = (0..columns.len())
                .filter(|&i| columns[i].is_some_and(|column| determined.contains(&column)))
                .collect();
            Some(
                FunctionalDependence::new(sources, targets, dependency.nullable)
                    .with_mode(Dependency::Multi),
            )
        })
        .collect();
    Some(FunctionalDependencies::new(dependencies))
}

/// The column of `input` that `expr` is, under any alias.
fn column_index(expr: &Expr, input: &DFSchema) -> Option<usize> {
    match expr {
        Expr::Column(column) => input.maybe_index_of_column(column),
        Expr::Alias(alias) => column_index(&alias.expr, input),
        _ => None,
    }
}

/// Where in `columns` each of `sources` first is, in order, if all are there.
fn positions(sources: &[usize], columns: &[Option<usize>]) -> Option<Vec<usize>> {
    let mut found = sources
        .iter()
        .map(|source| columns.iter().position(|column| *column == Some(*source)))
        .collect::<Option<Vec<_>>>()?;
    found.sort_unstable();
    Some(found)
}

/// Every column that `dependency`'s key determines, by it and by the
/// dependencies `known` that follow from it, of the input's `width` columns.
fn determined_by(
    dependency: &FunctionalDependence,
    known: &FunctionalDependencies,
    width: usize,
) -> BTreeSet<usize> {
    if dependency.mode == Dependency::Single {
        return (0..width).collect();
    }
    let mut determined: BTreeSet<usize> = dependency
        .source_indices
        .iter()
        .chain(&dependency.target_indices)
        .copied()
        .collect();
    loop {
        let before = determined.len();
        for next in known.iter() {
            if next.source_indices.iter().all(|i| determined.contains(i)) {
                determined.extend(&next.target_indices);
            }
        }
        if determined.len() == before {
            return determined;
        }
    }
}
