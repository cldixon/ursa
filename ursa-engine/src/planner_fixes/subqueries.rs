//! Subqueries outside a plain `WHERE` condition (URSA-179, URSA-217).
//!
//! DataFusion runs `EXISTS`, `IN (SELECT …)` and a correlated scalar subquery
//! as a join, but looks for them in few places: the first two in a `Filter`,
//! the last in a `Filter` or a `Projection`. Anywhere else the query fails in
//! the physical planner. And in a `Filter` it takes some for what they are
//! not: `NOT IN` under an `OR` reads a NULL as "no match", and `EXISTS` over
//! `SELECT count(*) …`, which always has a row, reads an empty group as none.
//!
//! Two rules put that right:
//!
//! - [`HoistSubqueries`], the last analyzer rule, moves each subquery out of
//!   an aggregate (its `FILTER`, arguments and `GROUP BY` keys), a window, a
//!   sort or a join condition into a projection below it.
//! - [`SubqueryValues`], an optimizer rule before DataFusion's own, turns
//!   `EXISTS` and `IN` in a projection into values: the `mark` column of a
//!   `LeftMark` join, which says whether a row has a match. It does the same
//!   for those in a filter that DataFusion gets wrong.
//!
//! `x IN (q)` as a value has three outcomes, and needs up to three marks:
//! true if a row of `q` equals `x`; else NULL if `x` is NULL and `q` has a
//! row, or if `q` has a NULL; else false.

use std::collections::BTreeSet;
use std::sync::Arc;

use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{
    Transformed, TransformedResult, TreeNode, TreeNodeRecursion, TreeNodeRewriter,
};
use datafusion::common::{Column, DFSchema, JoinType, Result, ScalarValue};
use datafusion::functions_aggregate::expr_fn::count;
use datafusion::logical_expr::expr::{Exists, InSubquery};
use datafusion::logical_expr::utils::{conjunction, split_conjunction_owned};
use datafusion::logical_expr::{
    lit, when, Aggregate, Expr, ExprSchemable, Filter, Join, LogicalPlan, LogicalPlanBuilder,
    Operator, Projection, Sort, Subquery, Window,
};
use datafusion::optimizer::decorrelate::PullUpCorrelatedExpr;
use datafusion::optimizer::{AnalyzerRule, ApplyOrder, OptimizerConfig, OptimizerRule};

/// DataFusion's rule that [`SubqueryValues`] goes before.
pub(super) const DECORRELATE: &str = "decorrelate_predicate_subquery";

/// Moves subqueries into projections (see the module's documentation).
#[derive(Debug)]
pub(crate) struct HoistSubqueries;

impl AnalyzerRule for HoistSubqueries {
    fn analyze(&self, plan: LogicalPlan, _config: &ConfigOptions) -> Result<LogicalPlan> {
        let mut next = 0;
        plan.transform_up_with_subqueries(|plan| hoist(plan, &mut next))
            .data()
    }

    fn name(&self) -> &str {
        "hoist_subqueries"
    }
}

fn hoist(plan: LogicalPlan, next: &mut usize) -> Result<Transformed<LogicalPlan>> {
    let wanted = match &plan {
        LogicalPlan::Aggregate(_) | LogicalPlan::Window(_) | LogicalPlan::Sort(_) => {
            plan.expressions().iter().any(has_join_subquery)
        }
        LogicalPlan::Join(join) => join.filter.as_ref().is_some_and(has_join_subquery),
        _ => false,
    };
    if !wanted {
        return Ok(Transformed::no(plan));
    }
    let schema = Arc::clone(plan.schema());
    let moved = match plan {
        LogicalPlan::Aggregate(aggregate) => {
            let mut below = Below::new(aggregate.input, next);
            let group = below.take_all(aggregate.group_expr)?;
            let aggregates = below.take_all(aggregate.aggr_expr)?;
            LogicalPlan::Aggregate(Aggregate::try_new(below.build()?, group, aggregates)?)
        }
        LogicalPlan::Window(window) => {
            let mut below = Below::new(window.input, next);
            let windows = below.take_all(window.window_expr)?;
            let window = LogicalPlan::Window(Window::try_new(windows, below.build()?)?);
            // A window keeps its input's columns, the subqueries' among them.
            return drop_hoisted(window, &schema);
        }
        LogicalPlan::Sort(sort) => {
            let mut below = Below::new(sort.input, next);
            let mut keys = Vec::with_capacity(sort.expr.len());
            for key in sort.expr {
                let expr = below.take(key.expr.clone())?;
                keys.push(key.with_expr(expr));
            }
            let sort = LogicalPlan::Sort(Sort {
                expr: keys,
                input: below.build_in_projection()?,
                fetch: sort.fetch,
            });
            return drop_hoisted(sort, &schema);
        }
        LogicalPlan::Join(join) => {
            let join = hoist_from_join(join, next)?;
            return drop_hoisted(join, &schema);
        }
        plan => plan,
    };
    // The same columns, under the names that were made from the subqueries.
    let names = moved
        .schema()
        .iter()
        .zip(schema.iter())
        .map(|(new, old)| {
            let column = Expr::Column(Column::from(new));
            match new.0 == old.0 && new.1.name() == old.1.name() {
                true => column,
                false => column.alias_qualified(old.0.cloned(), old.1.name()),
            }
        })
        .collect::<Vec<_>>();
    Ok(Transformed::yes(LogicalPlan::Projection(
        Projection::try_new(names, Arc::new(moved))?,
    )))
}

/// The columns of `schema` alone, out of those of `plan`. A window's own
/// columns come last and may be named after a subquery.
fn drop_hoisted(plan: LogicalPlan, schema: &DFSchema) -> Result<Transformed<LogicalPlan>> {
    let kept: Vec<_> = plan
        .schema()
        .iter()
        .filter(|(_, field)| !field.name().starts_with(HOISTED))
        .collect();
    let columns = kept
        .into_iter()
        .zip(schema.iter())
        .map(|(new, old)| {
            let column = Expr::Column(Column::from(new));
            match new.0 == old.0 && new.1.name() == old.1.name() {
                true => column,
                false => column.alias_qualified(old.0.cloned(), old.1.name()),
            }
        })
        .collect::<Vec<_>>();
    Ok(Transformed::yes(LogicalPlan::Projection(
        Projection::try_new(columns, Arc::new(plan))?,
    )))
}

/// The start of a hoisted subquery's column name.
const HOISTED: &str = "__ursa_subquery_";

/// A projection of an input's columns and the subqueries taken out of the
/// expressions above it.
struct Below<'a> {
    input: Arc<LogicalPlan>,
    taken: Vec<(Expr, String)>,
    next: &'a mut usize,
}

impl<'a> Below<'a> {
    fn new(input: Arc<LogicalPlan>, next: &'a mut usize) -> Self {
        Self {
            input,
            taken: Vec::new(),
            next,
        }
    }

    /// The column that has the value of `subquery`.
    fn column(&mut self, subquery: Expr) -> Expr {
        let name = match self.taken.iter().find(|(taken, _)| *taken == subquery) {
            Some((_, name)) => name.clone(),
            None => {
                *self.next += 1;
                let name = format!("{HOISTED}{}", self.next);
                self.taken.push((subquery, name.clone()));
                name
            }
        };
        Expr::Column(Column::new_unqualified(name))
    }

    /// `expr` with a column in the place of each subquery that is a join.
    fn take(&mut self, expr: Expr) -> Result<Expr> {
        expr.transform_down(|e| match is_join_subquery(&e) {
            true => Ok(Transformed::new(
                self.column(e),
                true,
                TreeNodeRecursion::Jump,
            )),
            false => Ok(Transformed::no(e)),
        })
        .data()
    }

    fn take_all(&mut self, exprs: Vec<Expr>) -> Result<Vec<Expr>> {
        exprs.into_iter().map(|e| self.take(e)).collect()
    }

    /// [`Below::build`], for a sort: its input is the projection of the
    /// `SELECT` list, and a subquery may read a column that is not in it
    /// (`SELECT k … ORDER BY EXISTS (… = t.id)`). DataFusion adds the columns
    /// a sort key reads to that projection, but not a subquery's, so there
    /// the subqueries go into it themselves.
    fn build_in_projection(self) -> Result<Arc<LogicalPlan>> {
        let found = |plan: &LogicalPlan| {
            self.taken
                .iter()
                .all(|(e, _)| columns_read(e).iter().all(|c| plan.schema().has_column(c)))
        };
        if let LogicalPlan::Projection(select) = self.input.as_ref() {
            if !found(&self.input) && found(&select.input) {
                let mut exprs = select.expr.clone();
                exprs.extend(self.taken.into_iter().map(|(e, name)| e.alias(name)));
                return Ok(Arc::new(LogicalPlan::Projection(Projection::try_new(
                    exprs,
                    Arc::clone(&select.input),
                )?)));
            }
        }
        self.build()
    }

    fn build(self) -> Result<Arc<LogicalPlan>> {
        if self.taken.is_empty() {
            return Ok(self.input);
        }
        let mut columns: Vec<Expr> = self
            .input
            .schema()
            .iter()
            .map(|c| Expr::Column(Column::from(c)))
            .collect();
        columns.extend(self.taken.into_iter().map(|(e, name)| e.alias(name)));
        Ok(Arc::new(LogicalPlan::Projection(Projection::try_new(
            columns, self.input,
        )?)))
    }
}

/// `join` with the subqueries of its condition in a projection of the side
/// whose columns they read. One that reads both sides is a filter over an
/// inner join; for an outer join it is left for DataFusion to refuse.
fn hoist_from_join(mut join: Join, next: &mut usize) -> Result<LogicalPlan> {
    let mut left = Below::new(Arc::clone(&join.left), next);
    let mut left_taken = Vec::new();
    let mut right_taken = Vec::new();
    let mut kept = Vec::new();
    let mut above = Vec::new();
    // Name every subquery with one counter, then give each side its own.
    for condition in split_conjunction_owned(join.filter.take().expect("checked by the caller")) {
        let mut both = false;
        let moved = condition
            .clone()
            .transform_down(|e| {
                if !is_join_subquery(&e) {
                    return Ok(Transformed::no(e));
                }
                let read = columns_read(&e);
                let side = if read.iter().all(|c| join.left.schema().has_column(c)) {
                    &mut left_taken
                } else if read.iter().all(|c| join.right.schema().has_column(c)) {
                    &mut right_taken
                } else {
                    both = true;
                    return Ok(Transformed::new(e, false, TreeNodeRecursion::Jump));
                };
                let column = left.column(e.clone());
                let (_, name) = left.taken.iter().find(|(taken, _)| *taken == e).unwrap();
                if !side.contains(&(e.clone(), name.clone())) {
                    side.push((e, name.clone()));
                }
                Ok(Transformed::new(column, true, TreeNodeRecursion::Jump))
            })
            .data()?;
        if both && join.join_type == JoinType::Inner {
            above.push(moved);
        } else {
            kept.push(moved);
        }
    }
    let counter = left.next;
    let side = |input: &Arc<LogicalPlan>, taken: Vec<(Expr, String)>, next: &mut usize| {
        Below {
            input: Arc::clone(input),
            taken,
            next,
        }
        .build()
    };
    let left_input = side(&join.left, left_taken, counter)?;
    let right_input = side(&join.right, right_taken, counter)?;
    let joined = LogicalPlan::Join(Join::try_new(
        left_input,
        right_input,
        join.on,
        conjunction(kept),
        join.join_type,
        join.join_constraint,
        join.null_equality,
        join.null_aware,
    )?);
    Ok(match conjunction(above) {
        Some(condition) => LogicalPlan::Filter(Filter::try_new(condition, Arc::new(joined))?),
        None => joined,
    })
}

/// The columns of the query around it that `subquery` reads.
fn columns_read(subquery: &Expr) -> BTreeSet<Column> {
    let mut read: BTreeSet<Column> = subquery.column_refs().into_iter().cloned().collect();
    subquery
        .apply(|e| {
            let plan = match e {
                Expr::Exists(e) => &e.subquery,
                Expr::InSubquery(e) => &e.subquery,
                Expr::ScalarSubquery(subquery) => subquery,
                Expr::SetComparison(e) => &e.subquery,
                _ => return Ok(TreeNodeRecursion::Continue),
            };
            for outer in &plan.outer_ref_columns {
                outer.apply(|e| {
                    if let Expr::OuterReferenceColumn(_, column) = e {
                        read.insert(column.clone());
                    }
                    Ok(TreeNodeRecursion::Continue)
                })?;
            }
            Ok(TreeNodeRecursion::Continue)
        })
        .expect("the visitor cannot fail");
    read
}

/// Whether `expr` is a subquery that runs as a join. An uncorrelated scalar
/// subquery is not: the physical planner runs it wherever it stands.
fn is_join_subquery(expr: &Expr) -> bool {
    match expr {
        Expr::Exists(_) | Expr::InSubquery(_) | Expr::SetComparison(_) => true,
        Expr::ScalarSubquery(subquery) => !subquery.outer_ref_columns.is_empty(),
        _ => false,
    }
}

fn has_join_subquery(expr: &Expr) -> bool {
    expr.exists(|e| Ok(is_join_subquery(e)))
        .expect("the visitor cannot fail")
}

/// Turns `EXISTS` and `IN` into values (see the module's documentation).
#[derive(Debug)]
pub(super) struct SubqueryValues;

impl OptimizerRule for SubqueryValues {
    fn name(&self) -> &str {
        "subquery_values"
    }

    fn apply_order(&self) -> Option<ApplyOrder> {
        None // it walks the plan itself, subqueries included
    }

    fn supports_rewrite(&self) -> bool {
        true
    }

    fn rewrite(
        &self,
        plan: LogicalPlan,
        config: &dyn OptimizerConfig,
    ) -> Result<Transformed<LogicalPlan>> {
        plan.transform_down_with_subqueries(|plan| match plan {
            LogicalPlan::Projection(projection) if projection.expr.iter().any(has_predicate) => {
                let mut values = Values::new(&projection.input, config);
                let mut exprs = Vec::with_capacity(projection.expr.len());
                for expr in projection.expr {
                    let (qualifier, field) = expr.to_field(projection.input.schema())?;
                    let value = values.of(expr)?;
                    exprs.push(match value.to_field(values.input.schema())? {
                        (q, f) if q == qualifier && f.name() == field.name() => value,
                        _ => value.alias_qualified(qualifier, field.name()),
                    });
                }
                if !values.changed {
                    return Ok(Transformed::no(LogicalPlan::Projection(
                        Projection::try_new(exprs, projection.input)?,
                    )));
                }
                Ok(Transformed::yes(LogicalPlan::Projection(
                    Projection::try_new(exprs, Arc::new(values.input))?,
                )))
            }
            LogicalPlan::Filter(filter) if has_predicate(&filter.predicate) => {
                let mut values = Values::new(&filter.input, config);
                let mut conditions = Vec::new();
                for condition in split_conjunction_owned(filter.predicate.clone()) {
                    let well = filters_well(&condition);
                    conditions.push(match has_predicate(&condition) && !well {
                        true => values.of(condition)?,
                        false => condition,
                    });
                }
                if !values.changed {
                    return Ok(Transformed::no(LogicalPlan::Filter(filter)));
                }
                let condition = conjunction(conditions).expect("the filter had a condition");
                let columns = filter.input.schema().columns();
                Ok(Transformed::yes(
                    LogicalPlanBuilder::from(values.input)
                        .filter(condition)?
                        .project(columns.into_iter().map(Expr::Column))?
                        .build()?,
                ))
            }
            plan => Ok(Transformed::no(plan)),
        })
    }
}

/// Whether `expr` holds an `EXISTS` or an `IN (SELECT …)`.
fn has_predicate(expr: &Expr) -> bool {
    expr.exists(|e| Ok(matches!(e, Expr::Exists(_) | Expr::InSubquery(_))))
        .expect("the visitor cannot fail")
}

/// Whether DataFusion filters by `condition` right, as one of the conditions
/// of a filter: taking a NULL for false changes nothing in it, and no
/// subquery has a row of its own for an empty group. It runs a subquery that
/// is the whole condition as a semi or anti join.
fn filters_well(condition: &Expr) -> bool {
    fn plain(subquery: &Subquery) -> bool {
        one_group(&subquery.subquery) == OneGroup::No && is_correlated(&subquery.subquery)
    }
    fn nulls_are_false(expr: &Expr) -> bool {
        match expr {
            Expr::BinaryExpr(b) if matches!(b.op, Operator::And | Operator::Or) => {
                nulls_are_false(&b.left) && nulls_are_false(&b.right)
            }
            Expr::Exists(e) => plain(&e.subquery),
            Expr::InSubquery(e) => {
                !e.negated
                    && !has_predicate(&e.expr)
                    && one_group(&e.subquery.subquery) == OneGroup::No
            }
            expr => !has_predicate(expr),
        }
    }
    // `NOT IN`, which has a join of its own for NULLs, but not one that takes
    // the conditions of a correlated subquery as well.
    let not_in = |e: &InSubquery| {
        !has_predicate(&e.expr)
            && one_group(&e.subquery.subquery) == OneGroup::No
            && !is_correlated(&e.subquery.subquery)
    };
    match condition {
        Expr::Not(e) => match e.as_ref() {
            Expr::Exists(e) => plain(&e.subquery),
            Expr::InSubquery(e) if !e.negated => not_in(e),
            Expr::InSubquery(e) => !has_predicate(&e.expr) && plain(&e.subquery),
            _ => false,
        },
        Expr::InSubquery(e) if e.negated => not_in(e),
        condition => nulls_are_false(condition),
    }
}

/// Whether a query has one group whatever its rows are.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum OneGroup {
    /// `SELECT count(*) FROM …`: it always has one row.
    Row,
    /// The same with `HAVING`: one row or none.
    AtMostARow,
    No,
}

fn one_group(plan: &LogicalPlan) -> OneGroup {
    match plan {
        LogicalPlan::Aggregate(a) if a.group_expr.is_empty() => OneGroup::Row,
        LogicalPlan::Projection(p) => one_group(&p.input),
        LogicalPlan::SubqueryAlias(a) => one_group(&a.input),
        LogicalPlan::Sort(s) if s.fetch.is_none() => one_group(&s.input),
        LogicalPlan::Filter(f) => match one_group(&f.input) {
            OneGroup::No => OneGroup::No,
            _ => OneGroup::AtMostARow,
        },
        _ => OneGroup::No,
    }
}

fn is_correlated(plan: &LogicalPlan) -> bool {
    !plan.all_out_ref_exprs().is_empty()
}

/// The values of predicates over `input`, which gets a join for each.
struct Values<'a> {
    input: LogicalPlan,
    config: &'a dyn OptimizerConfig,
    changed: bool,
}

impl<'a> Values<'a> {
    fn new(input: &LogicalPlan, config: &'a dyn OptimizerConfig) -> Self {
        Self {
            input: input.clone(),
            config,
            changed: false,
        }
    }

    /// `expr` with a value in the place of each predicate. One that cannot
    /// be a join is left as it is, for DataFusion to refuse.
    fn of(&mut self, expr: Expr) -> Result<Expr> {
        expr.rewrite(self).data()
    }

    /// Whether `subquery` has a row.
    fn exists(&mut self, subquery: &LogicalPlan) -> Result<Option<Expr>> {
        match one_group(subquery) {
            OneGroup::Row => return Ok(Some(lit(true))),
            OneGroup::AtMostARow if is_correlated(subquery) => {
                let row = LogicalPlanBuilder::from(subquery.clone())
                    .project([lit(true).alias("row")])?
                    .build()?;
                return Ok(Some(Expr::IsTrue(Box::new(scalar(row)))));
            }
            _ => {}
        }
        if is_correlated(subquery) {
            return self.mark(subquery, None);
        }
        let rows = LogicalPlanBuilder::from(subquery.clone())
            .limit(0, Some(1))?
            .aggregate(Vec::<Expr>::new(), [count(lit(1i64)).alias("rows")])?
            .build()?;
        Ok(Some(scalar(rows).gt(lit(0i64))))
    }

    /// `value IN (subquery)`.
    fn is_in(&mut self, value: Expr, subquery: &LogicalPlan) -> Result<Option<Expr>> {
        match one_group(subquery) {
            OneGroup::Row => return Ok(Some(value.eq(scalar(subquery.clone())))),
            OneGroup::AtMostARow if is_correlated(subquery) => {
                let Some(row) = self.exists(subquery)? else {
                    return Ok(None);
                };
                let equal = value.eq(scalar(subquery.clone()));
                return when(row, equal).otherwise(lit(false)).map(Some);
            }
            _ => {}
        }
        let subquery = &with_named_value(subquery)?;
        let null = || lit(ScalarValue::Boolean(None));
        let maybe_null = value.nullable(self.input.schema())?;
        let Some(equal) = self.mark(subquery, Some(&value))? else {
            return Ok(None);
        };
        let column = subquery.schema().qualified_field(0);
        let nulls = column.1.is_nullable();
        if !maybe_null && !nulls {
            return Ok(Some(equal));
        }
        let mut outcome = when(equal, lit(true));
        if maybe_null {
            let Some(row) = self.exists(subquery)? else {
                return Ok(None);
            };
            outcome = outcome.when(value.is_null().and(row), null());
        }
        if nulls {
            let nulls = LogicalPlanBuilder::from(subquery.clone())
                .filter(Expr::Column(Column::from(column)).is_null())?
                .build()?;
            let Some(row) = self.exists(&nulls)? else {
                return Ok(None);
            };
            outcome = outcome.when(row, null());
        }
        outcome.otherwise(lit(false)).map(Some)
    }

    /// The mark of a join with `subquery`: whether it has a row, one that
    /// equals `value` if there is one.
    fn mark(&mut self, subquery: &LogicalPlan, value: Option<&Expr>) -> Result<Option<Expr>> {
        let first = Column::from(subquery.schema().qualified_field(0));
        let in_predicate = match value {
            Some(value) => {
                let output = subquery.head_output_expr()?;
                let output = output.unwrap_or_else(|| Expr::Column(first.clone()));
                Some(value.clone().eq(output))
            }
            None => None,
        };
        let mut pull_up = PullUpCorrelatedExpr::new()
            .with_in_predicate_opt(in_predicate)
            .with_exists_sub_query(value.is_none());
        let inner = subquery.clone().rewrite(&mut pull_up).data()?;
        if !pull_up.can_pull_up || pull_up.pulled_up_scalar_agg {
            return Ok(None);
        }
        let alias = self.config.alias_generator().next("__correlated_sq");
        let inner = LogicalPlanBuilder::from(inner)
            .alias(alias.as_str())?
            .build()?;
        let correlated: BTreeSet<&Column> = pull_up
            .correlated_subquery_cols_map
            .values()
            .flatten()
            .collect();
        let mut conditions = Vec::new();
        if let Some(value) = value {
            let first = Column::new(Some(alias.as_str()), first.name);
            conditions.push(value.clone().eq(Expr::Column(first)));
        }
        for condition in pull_up.join_filters {
            conditions.push(
                condition
                    .transform_up(|e| match e {
                        Expr::Column(c) if correlated.contains(&c) => Ok(Transformed::yes(
                            Expr::Column(Column::new(Some(alias.as_str()), c.name)),
                        )),
                        e => Ok(Transformed::no(e)),
                    })
                    .data()?,
            );
        }
        let condition = conjunction(conditions).unwrap_or_else(|| lit(true));
        // Only the columns the condition reads.
        let read: Vec<Expr> = inner
            .schema()
            .columns()
            .into_iter()
            .filter(|c| condition.column_refs().contains(c))
            .map(Expr::Column)
            .collect();
        let inner = match read.is_empty() {
            true => inner,
            false => LogicalPlanBuilder::from(inner).project(read)?.build()?,
        };
        self.input = LogicalPlanBuilder::from(self.input.clone())
            .join_on(inner, JoinType::LeftMark, Some(condition))?
            .build()?;
        Ok(Some(Expr::Column(Column::new(Some(alias), "mark"))))
    }
}

impl TreeNodeRewriter for Values<'_> {
    type Node = Expr;

    fn f_up(&mut self, expr: Expr) -> Result<Transformed<Expr>> {
        let before = self.input.clone();
        let (value, negated) = match &expr {
            Expr::Exists(Exists { subquery, negated }) => {
                (self.exists(&subquery.subquery)?, *negated)
            }
            Expr::InSubquery(InSubquery {
                expr,
                subquery,
                negated,
            }) => (
                self.is_in(expr.as_ref().clone(), &subquery.subquery)?,
                *negated,
            ),
            _ => return Ok(Transformed::no(expr)),
        };
        let Some(value) = value else {
            self.input = before;
            return Ok(Transformed::no(expr));
        };
        self.changed = true;
        Ok(Transformed::yes(match negated {
            true => Expr::Not(Box::new(value)),
            false => value,
        }))
    }
}

/// The subquery of an `IN` with a name for a value it computes. A cast has
/// the name of its column, which the join may need beside it.
fn with_named_value(subquery: &LogicalPlan) -> Result<LogicalPlan> {
    Ok(match subquery {
        LogicalPlan::Projection(p)
            if p.expr.len() == 1 && !matches!(p.expr[0], Expr::Column(_)) =>
        {
            let value = p.expr[0].clone().unalias().alias("__ursa_value");
            LogicalPlan::Projection(Projection::try_new(vec![value], Arc::clone(&p.input))?)
        }
        subquery => subquery.clone(),
    })
}

/// `plan`, of one column and at most one row, as a scalar subquery.
fn scalar(plan: LogicalPlan) -> Expr {
    Expr::ScalarSubquery(Subquery {
        outer_ref_columns: plan.all_out_ref_exprs(),
        subquery: Arc::new(plan),
        spans: Default::default(),
    })
}
