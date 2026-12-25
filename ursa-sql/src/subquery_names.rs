//! `SELECT (SELECT count(*) FROM t), (SELECT count(*) FROM u)`: columns named
//! by their text (URSA-179).
//!
//! DataFusion names a column without an alias after its expression, and
//! writes every subquery in it as `<subquery>`. Two of them in one `SELECT`
//! list had the same name, which it refuses. As in DuckDB, each has its SQL
//! for a name.

use std::ops::ControlFlow;

use datafusion::sql::parser::Statement as DFStatement;
use datafusion::sql::sqlparser::ast::{
    visit_expressions, Expr, Ident, Query, SelectItem, SetExpr, VisitorMut,
};

use crate::duckdb::for_each_mut;

/// Give each column of a `SELECT` list that has a subquery in it, and no
/// alias, its text as one.
pub(crate) fn name(statement: &mut DFStatement) {
    for_each_mut(statement, &mut Namer);
}

struct Namer;

impl VisitorMut for Namer {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        name_in(&mut query.body);
        ControlFlow::Continue(())
    }
}

fn name_in(body: &mut SetExpr) {
    match body {
        SetExpr::Select(select) => {
            for item in &mut select.projection {
                if let SelectItem::UnnamedExpr(expr) = item {
                    if has_subquery(expr) {
                        *item = SelectItem::ExprWithAlias {
                            alias: Ident::with_quote('"', expr.to_string()),
                            expr: expr.clone(),
                        };
                    }
                }
            }
        }
        SetExpr::SetOperation { left, right, .. } => {
            name_in(left);
            name_in(right);
        }
        // A query in brackets is visited as a query of its own.
        _ => {}
    }
}

fn has_subquery(expr: &Expr) -> bool {
    visit_expressions(expr, |e| match e {
        Expr::Subquery(_) | Expr::Exists { .. } | Expr::InSubquery { .. } => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    })
    .is_break()
}
