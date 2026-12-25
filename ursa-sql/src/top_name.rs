//! `SELECT top, id FROM t`: a column called `top` first in a `SELECT` list
//! (URSA-216).
//!
//! sqlparser reads `TOP` after `SELECT` as SQL Server's `SELECT TOP 10 …`,
//! whatever follows it, so `SELECT top FROM t` was a syntax error. DuckDB
//! has no such clause. Before the statement is parsed, a `top` there that no
//! number or `(` follows is quoted. (Elsewhere in the list `top` needs no
//! rewrite: see `ursa_engine::dialect`.)

use datafusion::sql::sqlparser::dialect::Dialect;
use datafusion::sql::sqlparser::tokenizer::{Token, Tokenizer};

use crate::parser::byte_offset;
use crate::source_map::Rewritten;

/// `sql` with quotes around each `top` that is the first column of a
/// `SELECT`. Text that does not tokenize is returned as it is.
pub(crate) fn rewrite_mapped(sql: &str, dialect: &dyn Dialect) -> Rewritten {
    let mut out = Rewritten::new(sql.len());
    if !sql.to_ascii_lowercase().contains("top") {
        return out.finish(sql);
    }
    let Ok(tokens) = Tokenizer::new(dialect, sql).tokenize_with_location() else {
        return out.finish(sql);
    };
    let tokens: Vec<_> = tokens
        .iter()
        .filter(|t| !matches!(t.token, Token::Whitespace(_)))
        .collect();
    let word = |i: Option<usize>, w: &str| match i.and_then(|i| tokens.get(i)).map(|t| &t.token) {
        Some(Token::Word(word)) => word.quote_style.is_none() && word.value.eq_ignore_ascii_case(w),
        _ => false,
    };
    for i in 1..tokens.len() {
        let before = i.checked_sub(1);
        let first = word(before, "SELECT")
            || ((word(before, "DISTINCT") || word(before, "ALL"))
                && word(i.checked_sub(2), "SELECT"));
        if !first
            || !word(Some(i), "TOP")
            || matches!(
                tokens.get(i + 1).map(|t| &t.token),
                Some(Token::Number(..) | Token::LParen)
            )
        {
            continue;
        }
        let span = tokens[i].span;
        if let (Some(from), Some(to)) = (byte_offset(sql, span.start), byte_offset(sql, span.end)) {
            out.replace(sql, from, to, "\"top\"");
        }
    }
    out.finish(sql)
}

#[cfg(test)]
mod tests {
    use datafusion::sql::sqlparser::dialect::GenericDialect;

    use super::*;

    #[test]
    fn a_first_column_called_top_is_quoted() {
        for (sql, expected) in [
            ("SELECT top FROM t", "SELECT \"top\" FROM t"),
            (
                "select distinct Top, id from (select top + 1 as top from t)",
                "select distinct \"top\", id from (select \"top\" + 1 as top from t)",
            ),
            ("SELECT top.id FROM top", "SELECT \"top\".id FROM top"),
        ] {
            assert_eq!(rewrite_mapped(sql, &GenericDialect {}).text, expected);
        }
        for sql in [
            "SELECT TOP 5 id FROM t",
            "SELECT TOP (5) id FROM t",
            "SELECT id, top FROM t",
            "SELECT 'top' FROM t -- select top",
        ] {
            assert_eq!(rewrite_mapped(sql, &GenericDialect {}).text, sql);
        }
    }
}
