//! A row value on the left of `IN` or `NOT IN` with a subquery,
//! `WHERE (src, dst) NOT IN (SELECT src, dst FROM q)`, as DuckDB and
//! Postgres take it (URSA-165). DataFusion takes one column only ("Too many
//! columns! The subquery should only return one column").
//!
//! Where it is a condition of `WHERE` or `HAVING` (ANDed with the others,
//! perhaps under `NOT`), the comparison becomes `EXISTS` subqueries, which
//! DataFusion plans as joins. A filter keeps a row only when the condition
//! is true, so NULL and false need not be told apart, and the rewrite gives
//! SQL's answer exactly, NULLs included:
//!
//! - `(a, b) IN (q)` is true when a row of `q` equals `(a, b)` in every
//!   column: `EXISTS (… WHERE c1 = a AND c2 = b)`.
//! - `(a, b) NOT IN (q)` is true when every row of `q` differs from `(a, b)`
//!   in some column (is `false` there, not NULL). Equivalently, no row of `q`
//!   could match: none equals in every column, none with a NULL equals in
//!   its other columns, and, for a left row with NULLs, none equals it in its
//!   columns that are not NULL. Each of those is a subquery of its own,
//!   joined on equal columns, so none needs a join that compares every pair
//!   of rows, except over the rows of `q` that hold a NULL (usually none).
//!   With more than three columns that takes too many subqueries, and one
//!   subquery that compares every pair is used instead.
//!
//! Anywhere else (the `SELECT` list, under `OR`), DataFusion runs no subquery
//! of one column either, and the statement is refused with a message that
//! says where it works.

use std::ops::ControlFlow;

use datafusion::error::{DataFusionError, Result};
use datafusion::sql::parser::Statement as DFStatement;
use datafusion::sql::sqlparser::ast::{
    BinaryOperator, Expr, Query, SelectItem, SetExpr, UnaryOperator, VisitorMut,
};
use datafusion::sql::sqlparser::dialect::GenericDialect;
use datafusion::sql::sqlparser::parser::Parser;

use crate::duckdb::for_each_mut;

/// The most columns `NOT IN` is split into equi-join subqueries for: the
/// split takes `2^n - 2` subqueries for the left rows with NULLs.
const SPLIT_UP_TO: usize = 3;

/// Rewrite each row-value `IN (subquery)` that is a condition of `WHERE` or
/// `HAVING`; refuse one anywhere else. `true` if any was rewritten.
pub(crate) fn rewrite(statement: &mut DFStatement) -> Result<bool> {
    let mut rewriter = Rewriter {
        next: 0,
        error: None,
    };
    for_each_mut(statement, &mut rewriter);
    if let Some(e) = rewriter.error {
        return Err(e);
    }
    let mut refuse = Refuse { found: false };
    for_each_mut(statement, &mut refuse);
    if refuse.found {
        return Err(DataFusionError::NotImplemented(
            ONLY_AS_A_CONDITION.to_string(),
        ));
    }
    Ok(rewriter.next > 0)
}

struct Rewriter {
    /// Numbers the derived tables, so nested rewrites have names of their own.
    next: usize,
    error: Option<DataFusionError>,
}

impl VisitorMut for Rewriter {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        if let Err(e) = self.rewrite_set_expr(&mut query.body) {
            self.error = Some(e);
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }
}

impl Rewriter {
    fn rewrite_set_expr(&mut self, body: &mut SetExpr) -> Result<()> {
        match body {
            SetExpr::Select(select) => {
                for condition in [&mut select.selection, &mut select.having]
                    .into_iter()
                    .flatten()
                {
                    self.rewrite_condition(condition)?;
                }
                Ok(())
            }
            SetExpr::SetOperation { left, right, .. } => {
                self.rewrite_set_expr(left)?;
                self.rewrite_set_expr(right)
            }
            // A nested query is visited as a query of its own.
            _ => Ok(()),
        }
    }

    /// Rewrite the row-value `IN`s among the conjuncts of `condition`.
    fn rewrite_condition(&mut self, condition: &mut Expr) -> Result<()> {
        match condition {
            Expr::BinaryOp {
                left,
                op: BinaryOperator::And,
                right,
            } => {
                self.rewrite_condition(left)?;
                self.rewrite_condition(right)
            }
            Expr::Nested(inner) => self.rewrite_condition(inner),
            Expr::UnaryOp {
                op: UnaryOperator::Not,
                expr,
            } => {
                // `NOT ((a, b) IN (q))` is `(a, b) NOT IN (q)`.
                let mut inner = expr.as_mut();
                while let Expr::Nested(nested) = inner {
                    inner = nested.as_mut();
                }
                if let Expr::InSubquery {
                    expr: left,
                    subquery,
                    negated,
                } = inner
                {
                    if let Expr::Tuple(values) = left.as_ref() {
                        *condition = self.replacement(values, subquery, !*negated)?;
                    }
                }
                Ok(())
            }
            Expr::InSubquery {
                expr: left,
                subquery,
                negated,
            } => {
                if let Expr::Tuple(values) = left.as_ref() {
                    *condition = self.replacement(values, subquery, *negated)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The condition that `values [NOT] IN (subquery)` keeps rows by.
    fn replacement(&mut self, values: &[Expr], subquery: &Query, negated: bool) -> Result<Expr> {
        // As DuckDB says it, where the subquery's columns can be counted.
        if let SetExpr::Select(select) = subquery.body.as_ref() {
            let counted = select.projection.iter().all(|item| {
                matches!(
                    item,
                    SelectItem::UnnamedExpr(_) | SelectItem::ExprWithAlias { .. }
                )
            });
            if counted && select.projection.len() != values.len() {
                return Err(DataFusionError::Plan(format!(
                    "the subquery of IN returns {} columns, and the row value before it has {}",
                    select.projection.len(),
                    values.len()
                )));
            }
        }
        self.next += 1;
        let table = format!("__ursa_in_{}", self.next);
        let columns: Vec<String> = (1..=values.len())
            .map(|i| format!("__ursa_in_c{i}"))
            .collect();
        let from = format!("({subquery}) AS {table} ({})", columns.join(", "));
        let column = |i: usize| format!("{table}.{}", columns[i]);
        let value = |i: usize| format!("({})", values[i]);
        let equal = |positions: &[usize]| {
            positions
                .iter()
                .map(|&i| format!("{} = {}", column(i), value(i)))
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let all: Vec<usize> = (0..values.len()).collect();
        let exists = |condition: &str| format!("EXISTS (SELECT 1 FROM {from} WHERE {condition})");
        if !negated {
            return parse(&exists(&equal(&all)));
        }
        let could_equal = all
            .iter()
            .map(|&i| format!("({} = {}) IS NOT FALSE", column(i), value(i)))
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut conditions = Vec::new();
        if values.len() > SPLIT_UP_TO {
            conditions.push(format!("NOT {}", exists(&could_equal)));
        } else {
            // A row of the subquery equal in every column.
            conditions.push(format!("NOT {}", exists(&equal(&all))));
            // A row of the subquery with a NULL that could be equal.
            let has_null = all
                .iter()
                .map(|&i| format!("{} IS NULL", column(i)))
                .collect::<Vec<_>>()
                .join(" OR ");
            conditions.push(format!(
                "NOT {}",
                exists(&format!("({has_null}) AND {could_equal}"))
            ));
            // A left row with NULLs in some columns (not all): a row equal in
            // the others.
            for nulls in 1..(1usize << values.len()) - 1 {
                let (null, other): (Vec<usize>, Vec<usize>) =
                    all.iter().partition(|&&i| nulls & (1 << i) != 0);
                let null = null
                    .iter()
                    .map(|&i| format!("{} IS NULL", value(i)))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                // The test for NULL is part of the key: as a condition beside
                // it, it would be read for every pair of rows with that key.
                let equal = other
                    .iter()
                    .map(|&i| format!("{} = CASE WHEN {null} THEN {} END", column(i), value(i)))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                conditions.push(format!("NOT {}", exists(&equal)));
            }
            // A left row of NULLs only: any row at all.
            let not_all_null = all
                .iter()
                .map(|&i| format!("{} IS NOT NULL", value(i)))
                .collect::<Vec<_>>()
                .join(" OR ");
            conditions.push(format!(
                "({not_all_null} OR NOT EXISTS (SELECT 1 FROM {from}))"
            ));
        }
        parse(&format!("({})", conditions.join(" AND ")))
    }
}

fn parse(sql: &str) -> Result<Expr> {
    Parser::new(&GenericDialect {})
        .try_with_sql(sql)
        .and_then(|mut p| p.parse_expr())
        .map_err(|e| DataFusionError::Internal(format!("rewriting a row value IN: {e}, in {sql}")))
}

/// `err`, from a statement with a row value `IN` rewritten, with what to do
/// if its subquery refers to the outer query. DataFusion does not plan a
/// correlated subquery in `FROM` inside `EXISTS`, and says that a column is
/// not found (DuckDB 2.0.1 does not run a correlated row value `IN` either).
pub(crate) fn explain(err: DataFusionError) -> DataFusionError {
    let message = ursa_engine::user_message(&err);
    if !message.starts_with("No field named") {
        return err;
    }
    DataFusionError::Plan(format!(
        "{message}. If the subquery of a row value IN refers to the outer query, that is not \
         supported yet; write it with EXISTS (SELECT 1 FROM … WHERE x = a AND y = b)"
    ))
}

/// Finds a row-value `IN (subquery)` left where it was not rewritten.
struct Refuse {
    found: bool,
}

impl VisitorMut for Refuse {
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &mut Expr) -> ControlFlow<()> {
        if let Expr::InSubquery { expr: left, .. } = expr {
            if matches!(left.as_ref(), Expr::Tuple(_)) {
                self.found = true;
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}

/// The refusal for a row value `IN (subquery)` that is not a condition.
const ONLY_AS_A_CONDITION: &str = "a row value IN (subquery), as (a, b) IN (SELECT x, y …), is \
     supported as a condition of WHERE or HAVING, ANDed with the others; elsewhere, as in the \
     SELECT list or under OR, write it with EXISTS (SELECT 1 FROM … WHERE x = a AND y = b)";
