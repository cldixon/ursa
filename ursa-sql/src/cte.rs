//! `WITH l AS [NOT] MATERIALIZED (…)`, and CTEs evaluated once (URSA-233).
//!
//! sqlparser reads `MATERIALIZED` in PostgreSQL's dialect only. [`rewrite`]
//! blanks the words out of the text, and [`restore`] puts what they said in
//! the statement parsed from it, so that a stored statement keeps them.
//!
//! [`plan`] plans a statement so that a CTE read more than once is evaluated
//! once where that matters: see [`ursa_engine::shared_cte`] for when, and how.

use std::collections::HashMap;
use std::ops::ControlFlow;

use datafusion::error::Result;
use datafusion::execution::context::SessionState;
use datafusion::logical_expr::{DdlStatement, LogicalPlan};
use datafusion::sql::parser::Statement as DFStatement;
use datafusion::sql::sqlparser::ast::{
    CteAsMaterialized, Ident, PipeOperator, Query, SetExpr, SetOperator, TableFactor, VisitorMut,
};
use datafusion::sql::sqlparser::dialect::Dialect;
use datafusion::sql::sqlparser::tokenizer::{Location, Token, Tokenizer};
use ursa_engine::shared_cte::{settle, Marks};

use crate::duckdb::for_each_mut;
use crate::parser::byte_offset;
use crate::source_map::Rewritten;

/// What was written of each CTE, by where its name is.
pub(crate) type Hints = HashMap<Location, CteAsMaterialized>;

/// `sql` with spaces for each `MATERIALIZED` and `NOT MATERIALIZED` of a CTE,
/// and what they said. No other place in it moves.
pub(crate) fn rewrite(sql: &str, dialect: &dyn Dialect) -> (Rewritten, Hints) {
    let mut out = Rewritten::new(sql.len());
    let mut hints = Hints::new();
    if !sql.to_ascii_lowercase().contains("materialized") {
        return (out.finish(sql), hints);
    }
    let Ok(tokens) = Tokenizer::new(dialect, sql).tokenize_with_location() else {
        return (out.finish(sql), hints);
    };
    let tokens: Vec<_> = tokens
        .iter()
        .filter(|t| !matches!(t.token, Token::Whitespace(_)))
        .collect();
    let word = |i: usize, w: &str| {
        matches!(tokens.get(i).map(|t| &t.token), Some(Token::Word(word))
            if word.quote_style.is_none() && word.value.eq_ignore_ascii_case(w))
    };
    for i in 0..tokens.len() {
        // `name [(columns)] AS [NOT] MATERIALIZED (`
        let not = word(i + 1, "NOT");
        let last = i + 1 + usize::from(not);
        if !word(i, "AS")
            || !word(last, "MATERIALIZED")
            || !matches!(tokens.get(last + 1).map(|t| &t.token), Some(Token::LParen))
        {
            continue;
        }
        let Some(mut name) = i.checked_sub(1) else {
            continue;
        };
        if tokens[name].token == Token::RParen {
            let columns = tokens[..name]
                .iter()
                .rposition(|t| t.token == Token::LParen);
            match columns.and_then(|paren| paren.checked_sub(1)) {
                Some(before) => name = before,
                None => continue,
            }
        }
        if !matches!(tokens[name].token, Token::Word(_)) {
            continue;
        }
        for token in &tokens[i + 1..=last] {
            let (from, to) = (token.span.start, token.span.end);
            if let (Some(from), Some(to)) = (byte_offset(sql, from), byte_offset(sql, to)) {
                out.replace(sql, from, to, &" ".repeat(to - from));
            }
        }
        let hint = if not {
            CteAsMaterialized::NotMaterialized
        } else {
            CteAsMaterialized::Materialized
        };
        hints.insert(tokens[name].span.start, hint);
    }
    (out.finish(sql), hints)
}

/// Give the CTEs of `statement` what was written of them.
pub(crate) fn restore(statement: &mut DFStatement, hints: &Hints) {
    if !hints.is_empty() {
        for_each_mut(statement, &mut Restore(hints));
    }
}

struct Restore<'a>(&'a Hints);

impl VisitorMut for Restore<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        for cte in query.with.iter_mut().flat_map(|with| &mut with.cte_tables) {
            if let Some(hint) = self.0.get(&cte.alias.name.span.start) {
                cte.materialized = Some(*hint);
            }
        }
        ControlFlow::Continue(())
    }
}

/// Plan `statement`, with the CTEs that must be evaluated once shared.
pub(crate) async fn plan(state: &SessionState, statement: DFStatement) -> Result<LogicalPlan> {
    let mut marked = statement.clone();
    let mut marker = Marker::default();
    for_each_mut(&mut marked, &mut marker);
    if marker.marks.is_empty() {
        return state.statement_to_plan(statement).await;
    }
    let Ok(plan) = state.statement_to_plan(marked).await else {
        // An error is the statement's own, without the marks.
        return state.statement_to_plan(statement).await;
    };
    let mut plan = settle(plan, &marker.marks)?;
    // A view keeps its text.
    if let LogicalPlan::Ddl(DdlStatement::CreateView(view)) = &mut plan {
        view.definition = Some(statement.to_string());
    }
    Ok(plan)
}

/// Marks the query of each CTE that may be shared: `query |> AS mark`, an
/// alias DataFusion's planner puts on the query's plan.
#[derive(Default)]
struct Marker {
    marks: Marks,
    /// How many table functions' arguments the visitor is in. An argument is
    /// shown in `EXPLAIN` as it is written, so a CTE defined there is left as
    /// it is, planned in place of each reference.
    arguments: usize,
}

impl VisitorMut for Marker {
    type Break = ();

    fn pre_visit_table_factor(&mut self, table: &mut TableFactor) -> ControlFlow<()> {
        self.arguments += usize::from(has_arguments(table));
        ControlFlow::Continue(())
    }

    fn post_visit_table_factor(&mut self, table: &mut TableFactor) -> ControlFlow<()> {
        self.arguments -= usize::from(has_arguments(table));
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        if self.arguments > 0 {
            return ControlFlow::Continue(());
        }
        let Some(with) = &mut query.with else {
            return ControlFlow::Continue(());
        };
        for cte in &mut with.cte_tables {
            // DataFusion plans the terms of a recursive CTE apart.
            let recursive = with.recursive
                && matches!(
                    *cte.query.body,
                    SetExpr::SetOperation {
                        op: SetOperator::Union,
                        ..
                    }
                );
            if recursive || cte.materialized == Some(CteAsMaterialized::NotMaterialized) {
                continue;
            }
            let materialized = cte.materialized == Some(CteAsMaterialized::Materialized);
            let mark = self.marks.mark(cte.alias.name.value.clone(), materialized);
            cte.query.pipe_operators.push(PipeOperator::As {
                alias: Ident::new(mark),
            });
        }
        ControlFlow::Continue(())
    }
}

fn has_arguments(table: &TableFactor) -> bool {
    matches!(
        table,
        TableFactor::Table { args: Some(_), .. } | TableFactor::Function { .. }
    )
}

#[cfg(test)]
mod tests {
    use crate::{parse_sql, UrsaStatement};

    #[test]
    fn materialized_is_kept_in_the_statement() {
        for sql in [
            "WITH l AS MATERIALIZED (SELECT 1 AS a) SELECT * FROM l",
            "WITH l (a, b) AS NOT MATERIALIZED (SELECT 1, 2), m AS (SELECT 3) SELECT * FROM l, m",
            "SELECT (WITH l AS MATERIALIZED (SELECT 1) SELECT * FROM l)",
            "CREATE VIEW v AS WITH l AS MATERIALIZED (SELECT 1 AS a) SELECT * FROM l",
            "SELECT materialized AS materialized FROM t",
        ] {
            let statement = parse_sql(sql).unwrap().remove(0);
            assert_eq!(statement.to_string(), sql);
            assert_eq!(
                parse_sql(&statement.to_string()).unwrap().remove(0),
                statement
            );
        }
    }

    #[test]
    fn the_words_are_found_across_lines_and_in_any_case() {
        let sql = "WITH l AS not\n  /* why */ Materialized\n(SELECT 1) SELECT * FROM l";
        let UrsaStatement::DataFusion(statement) = parse_sql(sql).unwrap().remove(0) else {
            panic!("a query");
        };
        assert_eq!(
            statement.to_string(),
            "WITH l AS NOT MATERIALIZED (SELECT 1) SELECT * FROM l"
        );
    }

    #[test]
    fn a_syntax_error_after_the_words_is_where_it_was_written() {
        let sql = "WITH l AS MATERIALIZED (SELECT 1) SELECT * FORM l";
        let error = parse_sql(sql).unwrap_err().to_string();
        assert!(error.contains("Column: 44"), "{error}");
    }
}
