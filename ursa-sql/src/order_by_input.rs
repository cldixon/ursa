//! `ORDER BY` on an input column that a `SELECT` alias shadows (URSA-96):
//!
//! ```sql
//! SELECT round(p.pagerank, 4) AS pagerank FROM pagerank(g) p ORDER BY p.pagerank
//! ```
//!
//! SQL sorts by the input column `p.pagerank`: a qualified name in `ORDER BY`
//! is an input column, and only a bare name can mean an output column.
//! DataFusion 55 carries `p.pagerank` into the projection to sort on it,
//! where it meets the alias `pagerank`, and refuses the plan: "Schema
//! contains qualified field name p.pagerank and unqualified field name
//! pagerank which would be ambiguous" (apache/datafusion issue 26462).
//!
//! When a statement fails with that error, it is planned again ([`retry`])
//! with each such query's sort keys carried under names of their own, and
//! dropped above the sort:
//!
//! ```sql
//! SELECT * EXCLUDE (__ursa_order_1)
//! FROM (SELECT round(p.pagerank, 4) AS pagerank, p.pagerank AS __ursa_order_1
//!       FROM pagerank(g) p) AS __ursa_ordered
//! ORDER BY __ursa_order_1
//! ```
//!
//! A sort key that is a position, or a bare name of an output column, stays
//! as it is: it means the same column outside. `WITH`, `LIMIT` and `OFFSET`
//! stay on the outer query. A `SELECT DISTINCT` is left alone, as a hidden
//! column would change which rows are distinct; so is a set operation.

use std::ops::ControlFlow;

use datafusion::common::SchemaError;
use datafusion::error::DataFusionError;
use datafusion::sql::parser::Statement as DFStatement;
use datafusion::sql::sqlparser::ast::{
    Expr, Ident, OrderByKind, Query, SelectItem, SetExpr, Statement as SqlStatement, TableFactor,
    Value, Visit, Visitor, VisitorMut,
};
use datafusion::sql::sqlparser::dialect::GenericDialect;
use datafusion::sql::sqlparser::parser::Parser;

use crate::duckdb::for_each_mut;

/// The prefix of a carried sort key's name.
const KEY: &str = "__ursa_order_";

/// `statement` again, with shadowed input columns in `ORDER BY` carried
/// under names of their own, if `err` is the error DataFusion gives for them
/// and there is a query to rewrite.
pub(crate) fn retry(statement: &DFStatement, err: &DataFusionError) -> Option<DFStatement> {
    if !is_shadowed_sort_key(err) {
        return None;
    }
    let mut statement = statement.clone();
    let mut rewrite = CarrySortKeys { rewrote: false };
    for_each_mut(&mut statement, &mut rewrite);
    rewrite.rewrote.then_some(statement)
}

/// Whether `err` is DataFusion's refusal of a qualified and an unqualified
/// field of one name.
fn is_shadowed_sort_key(err: &DataFusionError) -> bool {
    matches!(
        err.find_root(),
        DataFusionError::SchemaError(field, _)
            if matches!(field.as_ref(), SchemaError::AmbiguousReference { field } if field.relation.is_some())
    )
}

struct CarrySortKeys {
    rewrote: bool,
}

impl VisitorMut for CarrySortKeys {
    type Break = ();

    // After the query's own subqueries, so the query this makes is not
    // visited again.
    fn post_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        if let Some(rewritten) = carry(query) {
            *query = rewritten;
            self.rewrote = true;
        }
        ControlFlow::Continue(())
    }
}

/// `query` with its sort keys carried through a derived table, if one of
/// them names an input column that an alias of its `SELECT` list shadows.
fn carry(query: &Query) -> Option<Query> {
    let order_by = query.order_by.as_ref()?;
    let OrderByKind::Expressions(keys) = &order_by.kind else {
        return None;
    };
    let SetExpr::Select(select) = query.body.as_ref() else {
        return None;
    };
    if select.distinct.is_some() {
        return None;
    }
    let aliases: Vec<String> = select
        .projection
        .iter()
        .filter_map(|item| match item {
            SelectItem::ExprWithAlias { alias, .. } => Some(normal(alias)),
            _ => None,
        })
        .collect();
    let outputs: Vec<String> = select.projection.iter().filter_map(output_name).collect();
    if !keys.iter().any(|k| shadows(&k.expr, &aliases)) {
        return None;
    }

    // The sort keys outside, and the ones carried inside.
    let mut inner_select = select.as_ref().clone();
    let mut outer_keys = keys.clone();
    let mut carried = Vec::new();
    for key in &mut outer_keys {
        if stays_outside(&key.expr, &outputs) {
            continue;
        }
        let name = Ident::new(format!("{KEY}{}", carried.len() + 1));
        inner_select.projection.push(SelectItem::ExprWithAlias {
            expr: key.expr.clone(),
            alias: name.clone(),
        });
        key.expr = Expr::Identifier(name.clone());
        carried.push(name.value);
    }

    // `SELECT * EXCLUDE (…) FROM (…) AS __ursa_ordered`, parsed, with the
    // query's own SELECT put in its derived table.
    let template = format!(
        "SELECT * EXCLUDE ({}) FROM (SELECT 1) AS __ursa_ordered",
        carried.join(", ")
    );
    let mut parsed = Parser::parse_sql(&GenericDialect {}, &template).ok()?;
    let SqlStatement::Query(mut outer) = parsed.pop()? else {
        return None;
    };
    let SetExpr::Select(outer_select) = outer.body.as_mut() else {
        return None;
    };
    let TableFactor::Derived { subquery, .. } = &mut outer_select.from.first_mut()?.relation else {
        return None;
    };
    *subquery.body = SetExpr::Select(Box::new(inner_select));

    let mut rewritten = query.clone();
    rewritten.body = outer.body;
    if let Some(order_by) = &mut rewritten.order_by {
        order_by.kind = OrderByKind::Expressions(outer_keys);
    }
    Some(rewritten)
}

/// Whether `expr` reads a qualified column whose name is one of `aliases`.
fn shadows(expr: &Expr, aliases: &[String]) -> bool {
    struct Find<'a> {
        aliases: &'a [String],
    }
    impl Visitor for Find<'_> {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            match expr {
                Expr::CompoundIdentifier(parts)
                    if parts
                        .last()
                        .is_some_and(|last| self.aliases.contains(&normal(last))) =>
                {
                    ControlFlow::Break(())
                }
                _ => ControlFlow::Continue(()),
            }
        }
    }
    expr.visit(&mut Find { aliases }).is_break()
}

/// Whether a sort key means the same outside the derived table: a position,
/// or the bare name of an output column.
fn stays_outside(expr: &Expr, outputs: &[String]) -> bool {
    match expr {
        Expr::Value(v) => matches!(v.value, Value::Number(..)),
        Expr::Identifier(name) => outputs.contains(&normal(name)),
        _ => false,
    }
}

/// The name of the column a `SELECT` item gives, where the item says it.
fn output_name(item: &SelectItem) -> Option<String> {
    match item {
        SelectItem::ExprWithAlias { alias, .. } => Some(normal(alias)),
        SelectItem::UnnamedExpr(Expr::Identifier(name)) => Some(normal(name)),
        SelectItem::UnnamedExpr(Expr::CompoundIdentifier(parts)) => parts.last().map(normal),
        _ => None,
    }
}

/// `ident` as DataFusion resolves it: unquoted names in lower case.
fn normal(ident: &Ident) -> String {
    match ident.quote_style {
        Some(_) => ident.value.clone(),
        None => ident.value.to_lowercase(),
    }
}
