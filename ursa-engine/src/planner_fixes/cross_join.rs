//! Reordering inner joins without losing their conditions (URSA-219).
//!
//! DataFusion's `eliminate_cross_join` takes a tree of inner joins apart into
//! its inputs and its equality conditions, and joins the inputs again so that
//! each shares a condition with those before it, to avoid cross joins. It has
//! two faults:
//!
//! - A condition that no single join can use is dropped. In `d CROSS JOIN s
//!   JOIN x ON … JOIN y ON y.v = x.v + s.k`, `y` is joined before `s`, and
//!   when `s` comes neither side of the condition is `s`'s alone.
//! - The tree's joins may compare NULLs differently (`=`, and `IS NOT
//!   DISTINCT FROM`, for which NULLs are equal), and the topmost join's way
//!   is used for all of them.
//!
//! This rule takes its place, under its name. It joins in the same order,
//! filters by each condition left over, and does not mix the two comparisons:
//! a join that compares the other way is one input, reordered on its own.

use std::sync::Arc;

use datafusion::common::tree_node::Transformed;
use datafusion::common::NullEquality;
use datafusion::error::Result;
use datafusion::logical_expr::logical_plan::{Filter, Join, JoinConstraint, Projection};
use datafusion::logical_expr::utils::{
    can_hash, conjunction, find_valid_equijoin_key_pair, split_conjunction_owned,
};
use datafusion::logical_expr::{BinaryExpr, Expr, ExprSchemable, JoinType, LogicalPlan, Operator};
use datafusion::optimizer::{OptimizerConfig, OptimizerRule};

/// The name of DataFusion's rule, and of this one.
pub(super) const NAME: &str = "eliminate_cross_join";

#[derive(Debug)]
pub(super) struct EliminateCrossJoin;

impl OptimizerRule for EliminateCrossJoin {
    fn name(&self) -> &str {
        NAME
    }

    fn supports_rewrite(&self) -> bool {
        true
    }

    fn rewrite(
        &self,
        plan: LogicalPlan,
        _config: &dyn OptimizerConfig,
    ) -> Result<Transformed<LogicalPlan>> {
        plan.transform_down_with_subqueries(|node| match node {
            LogicalPlan::Filter(filter) if is_inner_join(&filter.input) => {
                let Filter {
                    predicate, input, ..
                } = filter;
                match Arc::unwrap_or_clone(input) {
                    LogicalPlan::Join(join) => reorder(join, Some(predicate)).map(Transformed::yes),
                    input => Filter::try_new(predicate, Arc::new(input))
                        .map(|filter| Transformed::no(LogicalPlan::Filter(filter))),
                }
            }
            LogicalPlan::Join(join) if join.join_type == JoinType::Inner => {
                reorder(join, None).map(Transformed::yes)
            }
            node => Ok(Transformed::no(node)),
        })
    }
}

fn is_inner_join(plan: &LogicalPlan) -> bool {
    matches!(plan, LogicalPlan::Join(join) if join.join_type == JoinType::Inner)
}

/// An equality that may join two inputs.
struct Key {
    left: Expr,
    right: Expr,
    /// Whether a join was `ON` it, so that dropping it changes the rows. One
    /// found in the predicate above the joins only is still there.
    joined_on: bool,
    /// Whether a join of the new tree is `ON` it.
    used: bool,
}

/// A tree of inner joins, taken apart.
struct Joins {
    null_equality: NullEquality,
    inputs: Vec<LogicalPlan>,
    keys: Vec<Key>,
    /// The joins' other conditions.
    filters: Vec<Expr>,
}

impl Joins {
    fn take_apart(&mut self, join: Join) {
        self.filters.extend(join.filter);
        for (left, right) in join.on {
            self.add_key(left, right, true);
        }
        for input in [join.left, join.right] {
            match Arc::unwrap_or_clone(input) {
                LogicalPlan::Join(join)
                    if join.join_type == JoinType::Inner
                        && (join.on.is_empty() || join.null_equality == self.null_equality) =>
                {
                    self.take_apart(join)
                }
                input => self.inputs.push(input),
            }
        }
    }

    fn add_key(&mut self, left: Expr, right: Expr, joined_on: bool) {
        match self.key(&left, &right) {
            Some(i) => self.keys[i].joined_on |= joined_on,
            None => self.keys.push(Key {
                left,
                right,
                joined_on,
                used: false,
            }),
        }
    }

    fn key(&self, left: &Expr, right: &Expr) -> Option<usize> {
        self.keys.iter().position(|key| {
            (&key.left == left && &key.right == right) || (&key.left == right && &key.right == left)
        })
    }

    /// `left` joined to the first of the inputs left that shares a key with
    /// it, on every key they share, or else to the first of them.
    fn join_next(&mut self, left: LogicalPlan) -> Result<LogicalPlan> {
        let mut next = 0;
        let mut on = Vec::new();
        for (i, right) in self.inputs.iter().enumerate() {
            for key in &mut self.keys {
                let pair = find_valid_equijoin_key_pair(
                    &key.left,
                    &key.right,
                    left.schema(),
                    right.schema(),
                )?;
                if let Some(pair) = pair {
                    if can_hash(&pair.0.get_type(left.schema())?) {
                        key.used = true;
                        on.push(pair);
                    }
                }
            }
            if !on.is_empty() {
                next = i;
                break;
            }
        }
        let right = self.inputs.remove(next);
        Join::try_new(
            Arc::new(left),
            Arc::new(right),
            on,
            None,
            JoinType::Inner,
            JoinConstraint::On,
            self.null_equality,
            false,
        )
        .map(LogicalPlan::Join)
    }
}

/// `join` and the inner joins under it, and the `predicate` filtering it, with
/// the joins reordered.
fn reorder(join: Join, predicate: Option<Expr>) -> Result<LogicalPlan> {
    let schema = Arc::clone(&join.schema);
    let null_equality = if join.on.is_empty() {
        NullEquality::NullEqualsNothing
    } else {
        join.null_equality
    };
    let mut joins = Joins {
        null_equality,
        inputs: Vec::new(),
        keys: Vec::new(),
        filters: Vec::new(),
    };
    joins.take_apart(join);
    // The predicate's `=` is no key of joins for which NULLs are equal.
    let shares_keys = null_equality == NullEquality::NullEqualsNothing;
    if let (Some(predicate), true) = (&predicate, shares_keys) {
        for (left, right) in equalities(predicate) {
            joins.add_key(left, right, false);
        }
    }

    let mut plan = joins.inputs.remove(0);
    while !joins.inputs.is_empty() {
        plan = joins.join_next(plan)?;
    }
    if plan.schema() != &schema {
        plan = LogicalPlan::Projection(Projection::new_from_schema(Arc::new(plan), schema));
    }

    // `PushDownFilter` moves these to the joins they can go to.
    let equal = match null_equality {
        NullEquality::NullEqualsNothing => Operator::Eq,
        NullEquality::NullEqualsNull => Operator::IsNotDistinctFrom,
    };
    let left_over = joins
        .keys
        .iter()
        .filter(|key| key.joined_on && !key.used)
        .map(|key| {
            Expr::BinaryExpr(BinaryExpr::new(
                Box::new(key.left.clone()),
                equal,
                Box::new(key.right.clone()),
            ))
        });
    let filters: Vec<Expr> = joins.filters.iter().cloned().chain(left_over).collect();
    plan = filter(plan, filters)?;

    let Some(predicate) = predicate else {
        return Ok(plan);
    };
    // The predicate, but for the equalities now joined on.
    let rest = split_conjunction_owned(predicate)
        .into_iter()
        .filter(|condition| match condition {
            Expr::BinaryExpr(BinaryExpr {
                left,
                op: Operator::Eq,
                right,
            }) if shares_keys => !joins
                .key(left, right)
                .is_some_and(|key| joins.keys[key].used),
            _ => true,
        })
        .collect();
    filter(plan, rest)
}

fn filter(plan: LogicalPlan, conditions: Vec<Expr>) -> Result<LogicalPlan> {
    match conjunction(conditions) {
        Some(condition) => Filter::try_new(condition, Arc::new(plan)).map(LogicalPlan::Filter),
        None => Ok(plan),
    }
}

/// The equalities that hold wherever `predicate` does: those it is a
/// conjunction of, and those in both sides of an `OR`.
fn equalities(predicate: &Expr) -> Vec<(Expr, Expr)> {
    let Expr::BinaryExpr(BinaryExpr { left, op, right }) = predicate else {
        return Vec::new();
    };
    match op {
        Operator::Eq if left != right => vec![(left.as_ref().clone(), right.as_ref().clone())],
        Operator::And => {
            let mut both = equalities(left);
            both.extend(equalities(right));
            both
        }
        Operator::Or => {
            let on_the_right = equalities(right);
            let mut shared = equalities(left);
            shared.retain(|(l, r)| {
                on_the_right
                    .iter()
                    .any(|(a, b)| (l == a && r == b) || (l == b && r == a))
            });
            shared
        }
        _ => Vec::new(),
    }
}
