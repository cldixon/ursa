//! The SQL dialect Ursa parses with: the session's own, with sqlparser's
//! mistakes in it corrected.
//!
//! [`UrsaDialect`] wraps one of sqlparser's dialects (the session's
//! `datafusion.sql_parser.dialect`, `generic` by default) and answers every
//! question as that dialect does, apart from two:
//!
//! - **`IS [NOT] DISTINCT FROM`** (URSA-220). sqlparser 0.62 reads its right
//!   side as a whole expression, so `a IS DISTINCT FROM b AND c` was
//!   `a IS DISTINCT FROM (b AND c)`: a wrong answer without an error when
//!   `b` is a boolean, and a type error otherwise. Here the right side ends
//!   at anything that binds no tighter than `IS`, as in DuckDB and
//!   PostgreSQL: `AND`, `OR` and another `IS` end it; `=`, `<`, `+`, `IN`,
//!   `BETWEEN` and `LIKE` are part of it.
//! - **Column names that are not reserved in DuckDB** (URSA-216): `top`,
//!   `view`, `sort` and a few more ([`COLUMN_NAMES`]). sqlparser reserves
//!   them, and took the comma before one for a trailing comma, so
//!   `SELECT id, top FROM t` was a syntax error.
//!
//! Every place that parses SQL a user wrote uses this dialect: a statement
//! (`ursa_sql::UrsaParser` takes no other), and the conditions and `COLUMNS`
//! of a `GRAPH_TABLE` pattern.
//!
//! sqlparser adds methods to its `Dialect` trait in most releases, each with
//! a default. One that is not passed on here would take that default instead
//! of the wrapped dialect's answer, without a compiler error; a test holds
//! sqlparser's version, so that an upgrade brings this list up to date.

use std::any::TypeId;
use std::iter::Peekable;
use std::str::Chars;

use datafusion::sql::sqlparser::ast::{
    ColumnOption, Expr, GranteesType, Ident, ObjectNamePart, Statement,
};
use datafusion::sql::sqlparser::dialect::{dialect_from_str, Dialect, GenericDialect, Precedence};
use datafusion::sql::sqlparser::keywords::Keyword;
use datafusion::sql::sqlparser::parser::{Parser, ParserError};

/// Words sqlparser reserves as column names and DuckDB does not. Each is a
/// name in a `SELECT` list, and an alias without `AS`.
pub const COLUMN_NAMES: &[Keyword] = &[
    Keyword::TOP,
    Keyword::VIEW,
    Keyword::SORT,
    Keyword::CLUSTER,
    Keyword::DISTRIBUTE,
    Keyword::EXPLAIN,
];

/// One of sqlparser's dialects, corrected (see the module's documentation).
#[derive(Debug)]
pub struct UrsaDialect {
    inner: Box<dyn Dialect>,
}

impl UrsaDialect {
    /// The dialect sqlparser calls `name` (`generic`, `postgresql`, …), or
    /// `None` if it has none.
    pub fn named(name: impl AsRef<str>) -> Option<Self> {
        dialect_from_str(name).map(|inner| Self { inner })
    }
}

impl Default for UrsaDialect {
    /// sqlparser's generic dialect, Ursa's default.
    fn default() -> Self {
        Self {
            inner: Box::new(GenericDialect {}),
        }
    }
}

/// Pass each of these yes-or-no questions on to the wrapped dialect.
macro_rules! same_as_inner {
    ($($method:ident,)*) => {
        $(fn $method(&self) -> bool {
            self.inner.$method()
        })*
    };
}

impl Dialect for UrsaDialect {
    fn parse_infix(
        &self,
        parser: &mut Parser,
        expr: &Expr,
        precedence: u8,
    ) -> Option<Result<Expr, ParserError>> {
        use Keyword::{DISTINCT, FROM, IS, NOT};
        let make = if parser.parse_keywords(&[IS, DISTINCT, FROM]) {
            Expr::IsDistinctFrom
        } else if parser.parse_keywords(&[IS, NOT, DISTINCT, FROM]) {
            Expr::IsNotDistinctFrom
        } else {
            return self.inner.parse_infix(parser, expr, precedence);
        };
        let right = parser.parse_subexpr(self.prec_value(Precedence::Is));
        Some(right.map(|right| make(Box::new(expr.clone()), Box::new(right))))
    }

    fn is_column_alias(&self, kw: &Keyword, parser: &mut Parser) -> bool {
        COLUMN_NAMES.contains(kw) || self.inner.is_column_alias(kw, parser)
    }

    // Everything below is the wrapped dialect's answer.

    fn dialect(&self) -> TypeId {
        self.inner.dialect()
    }
    fn is_delimited_identifier_start(&self, ch: char) -> bool {
        self.inner.is_delimited_identifier_start(ch)
    }
    fn is_nested_delimited_identifier_start(&self, ch: char) -> bool {
        self.inner.is_nested_delimited_identifier_start(ch)
    }
    fn peek_nested_delimited_identifier_quotes(
        &self,
        chars: Peekable<Chars<'_>>,
    ) -> Option<(char, Option<char>)> {
        self.inner.peek_nested_delimited_identifier_quotes(chars)
    }
    fn identifier_quote_style(&self, identifier: &str) -> Option<char> {
        self.inner.identifier_quote_style(identifier)
    }
    fn is_identifier_start(&self, ch: char) -> bool {
        self.inner.is_identifier_start(ch)
    }
    fn is_identifier_part(&self, ch: char) -> bool {
        self.inner.is_identifier_part(ch)
    }
    fn is_custom_operator_part(&self, ch: char) -> bool {
        self.inner.is_custom_operator_part(ch)
    }
    fn parse_prefix(&self, parser: &mut Parser) -> Option<Result<Expr, ParserError>> {
        self.inner.parse_prefix(parser)
    }
    fn get_next_precedence(&self, parser: &Parser) -> Option<Result<u8, ParserError>> {
        self.inner.get_next_precedence(parser)
    }
    fn get_next_precedence_default(&self, parser: &Parser) -> Result<u8, ParserError> {
        self.inner.get_next_precedence_default(parser)
    }
    fn parse_statement(&self, parser: &mut Parser) -> Option<Result<Statement, ParserError>> {
        self.inner.parse_statement(parser)
    }
    fn parse_column_option(
        &self,
        parser: &mut Parser,
    ) -> Result<Option<Result<Option<ColumnOption>, ParserError>>, ParserError> {
        self.inner.parse_column_option(parser)
    }
    fn prec_value(&self, prec: Precedence) -> u8 {
        self.inner.prec_value(prec)
    }
    fn prec_unknown(&self) -> u8 {
        self.inner.prec_unknown()
    }
    fn is_reserved_for_identifier(&self, kw: Keyword) -> bool {
        self.inner.is_reserved_for_identifier(kw)
    }
    fn get_reserved_keywords_for_select_item_operator(&self) -> &[Keyword] {
        self.inner.get_reserved_keywords_for_select_item_operator()
    }
    fn get_reserved_grantees_types(&self) -> &[GranteesType] {
        self.inner.get_reserved_grantees_types()
    }
    fn is_select_item_alias(&self, explicit: bool, kw: &Keyword, parser: &mut Parser) -> bool {
        self.inner.is_select_item_alias(explicit, kw, parser)
    }
    fn is_table_factor(&self, kw: &Keyword, parser: &mut Parser) -> bool {
        self.inner.is_table_factor(kw, parser)
    }
    fn is_table_alias(&self, kw: &Keyword, parser: &mut Parser) -> bool {
        self.inner.is_table_alias(kw, parser)
    }
    fn is_table_factor_alias(&self, explicit: bool, kw: &Keyword, parser: &mut Parser) -> bool {
        self.inner.is_table_factor_alias(explicit, kw, parser)
    }
    fn is_identifier_generating_function_name(
        &self,
        ident: &Ident,
        name_parts: &[ObjectNamePart],
    ) -> bool {
        self.inner
            .is_identifier_generating_function_name(ident, name_parts)
    }

    same_as_inner! {
        supports_string_literal_backslash_escape,
        ignores_wildcard_escapes,
        supports_unicode_string_literal,
        supports_filter_during_aggregation,
        supports_window_clause_named_window_reference,
        supports_within_after_array_aggregation,
        supports_partition_by_after_order_by,
        supports_array_join_syntax,
        supports_group_by_expr,
        supports_group_by_with_modifier,
        supports_left_associative_joins_without_parens,
        supports_outer_join_operator,
        supports_cross_join_constraint,
        supports_connect_by,
        supports_execute_immediate,
        supports_match_recognize,
        supports_in_empty_list,
        supports_start_transaction_modifier,
        supports_end_transaction_modifier,
        supports_named_fn_args_with_eq_operator,
        supports_named_fn_args_with_colon_operator,
        supports_named_fn_args_with_assignment_operator,
        supports_named_fn_args_with_rarrow_operator,
        supports_named_fn_args_with_expr_name,
        supports_numeric_prefix,
        supports_numeric_literal_underscores,
        supports_window_function_null_treatment_arg,
        supports_dictionary_syntax,
        support_map_literal_syntax,
        supports_lambda_functions,
        supports_parenthesized_set_variables,
        supports_comma_separated_set_assignments,
        supports_update_order_by,
        supports_select_wildcard_except,
        convert_type_before_value,
        supports_triple_quoted_string,
        supports_trailing_commas,
        supports_limit_comma,
        supports_string_literal_concatenation,
        supports_string_literal_concatenation_with_newline,
        supports_projection_trailing_commas,
        supports_from_trailing_commas,
        supports_column_definition_trailing_commas,
        supports_object_name_double_dot_notation,
        supports_struct_literal,
        supports_empty_projections,
        supports_select_expr_star,
        supports_from_first_select,
        supports_from_first_insert,
        supports_pipe_operator,
        supports_user_host_grantee,
        supports_match_against,
        supports_select_wildcard_exclude,
        supports_select_exclude,
        supports_create_table_multi_schema_info_sources,
        supports_select_modifiers,
        describe_requires_table_keyword,
        allow_extract_custom,
        allow_extract_single_quotes,
        supports_extract_comma_syntax,
        supports_subquery_as_function_arg,
        supports_create_view_comment_syntax,
        supports_array_typedef_without_element_type,
        supports_parens_around_table_factor,
        supports_values_as_table_factor,
        supports_dollar_placeholder,
        supports_dollar_as_money_prefix,
        supports_create_index_with_clause,
        require_interval_qualifier,
        supports_explain_with_utility_options,
        supports_asc_desc_in_column_definition,
        supports_factorial_operator,
        supports_bitwise_shift_operators,
        supports_nested_comments,
        supports_multiline_comment_hints,
        supports_eq_alias_assignment,
        supports_try_convert,
        supports_bang_not_operator,
        supports_listen_notify,
        supports_load_data,
        supports_load_extension,
        supports_top_before_distinct,
        supports_boolean_literals,
        supports_show_like_before_in,
        supports_comment_on,
        supports_create_table_select,
        supports_partiql,
        supports_constraint_keyword_without_name,
        supports_key_column_option,
        supports_table_sample_before_alias,
        supports_insert_set,
        supports_insert_table_function,
        supports_insert_table_query,
        supports_insert_format,
        supports_insert_table_alias,
        supports_set_stmt_without_operator,
        supports_table_versioning,
        supports_string_escape_constant,
        supports_table_hints,
        requires_single_line_comment_whitespace,
        supports_array_typedef_with_brackets,
        supports_geometric_types,
        supports_order_by_all,
        supports_set_names,
        supports_space_separated_column_options,
        supports_alter_column_type_using,
        supports_comma_separated_drop_column_list,
        supports_notnull_operator,
        supports_data_type_signed_suffix,
        supports_interval_options,
        supports_create_table_like_parenthesized,
        supports_semantic_view_table_factor,
        supports_quote_delimited_string,
        supports_comment_optimizer_hint,
        supports_double_ampersand_operator,
        supports_binary_kw_as_cast,
        supports_select_wildcard_replace,
        supports_select_wildcard_ilike,
        supports_select_wildcard_rename,
        supports_select_wildcard_with_alias,
        supports_optimize_table,
        supports_install,
        supports_detach,
        supports_prewhere,
        supports_with_fill,
        supports_limit_by,
        supports_interpolate,
        supports_settings,
        supports_select_format,
        supports_comma_separated_trim,
        supports_cte_without_as,
        supports_select_item_multi_column_alias,
        supports_xml_expressions,
        supports_create_table_using,
        supports_long_type_as_bigint,
        supports_map_literal_with_angle_brackets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(sql: &str) -> Expr {
        Parser::new(&UrsaDialect::default())
            .try_with_sql(sql)
            .unwrap()
            .parse_expr()
            .unwrap()
    }

    /// `expr` with brackets around every comparison and logical operation.
    fn bracketed(expr: &Expr) -> String {
        match expr {
            Expr::BinaryOp { left, op, right } => {
                format!("({} {op} {})", bracketed(left), bracketed(right))
            }
            Expr::IsDistinctFrom(a, b) => format!("({} <> {})", bracketed(a), bracketed(b)),
            Expr::IsNotDistinctFrom(a, b) => format!("({} == {})", bracketed(a), bracketed(b)),
            Expr::UnaryOp { op, expr } => format!("({op} {})", bracketed(expr)),
            Expr::IsNull(e) => format!("({} isnull)", bracketed(e)),
            Expr::Between {
                expr, low, high, ..
            } => format!(
                "({} between {} {})",
                bracketed(expr),
                bracketed(low),
                bracketed(high)
            ),
            Expr::Nested(e) => format!("[{}]", bracketed(e)),
            other => other.to_string(),
        }
    }

    /// The right side ends where DuckDB 2.0.1 ends it.
    #[test]
    fn is_distinct_from_binds_as_is_does() {
        for (sql, expected) in [
            ("a IS DISTINCT FROM b AND c", "((a <> b) AND c)"),
            ("a IS NOT DISTINCT FROM b OR c", "((a == b) OR c)"),
            (
                "a IS NOT DISTINCT FROM b AND c IS DISTINCT FROM d OR e",
                "(((a == b) AND (c <> d)) OR e)",
            ),
            ("a IS DISTINCT FROM (b AND c)", "(a <> [(b AND c)])"),
            ("NOT a IS DISTINCT FROM b AND c", "((NOT (a <> b)) AND c)"),
            ("a IS DISTINCT FROM NOT b AND c", "((a <> (NOT b)) AND c)"),
            ("a IS DISTINCT FROM b = c", "(a <> (b = c))"),
            ("a = b IS DISTINCT FROM c", "((a = b) <> c)"),
            ("a IS DISTINCT FROM b + 1 AND c", "((a <> (b + 1)) AND c)"),
            ("a IS DISTINCT FROM b IS NULL", "((a <> b) isnull)"),
            ("a IS NULL IS DISTINCT FROM b", "((a isnull) <> b)"),
            (
                "a IS DISTINCT FROM b IS NOT DISTINCT FROM c",
                "((a <> b) == c)",
            ),
            (
                "a IS DISTINCT FROM b BETWEEN 1 AND 2 AND c",
                "((a <> (b between 1 2)) AND c)",
            ),
        ] {
            let expr = parsed(sql);
            assert_eq!(bracketed(&expr), expected, "{sql}");
            // Printed and read again (a stored view), it is the same.
            assert_eq!(parsed(&expr.to_string()), expr, "{sql}");
        }
    }

    /// The wrapped dialect is still recognised, and its answers are kept.
    #[test]
    fn the_wrapped_dialect_shows_through() {
        use datafusion::sql::sqlparser::dialect::{MySqlDialect, PostgreSqlDialect};

        let postgres = UrsaDialect::named("postgresql").unwrap();
        let postgres: &dyn Dialect = &postgres;
        assert!(postgres.is::<PostgreSqlDialect>());
        let mysql = UrsaDialect::named("mysql").unwrap();
        assert!((&mysql as &dyn Dialect).is::<MySqlDialect>());
        assert!(mysql.supports_string_literal_backslash_escape());
        assert!(!UrsaDialect::default().supports_string_literal_backslash_escape());
        assert!(UrsaDialect::named("no such dialect").is_none());
    }

    /// The methods passed on are those of this version of sqlparser. After
    /// an upgrade, compare `pub trait Dialect` in its `src/dialect/mod.rs`
    /// with the `impl` above, add what is new, and check whether it parses
    /// `IS DISTINCT FROM` itself by then.
    #[test]
    fn every_method_of_this_sqlparser_is_passed_on() {
        let lock = concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock");
        let lock = std::fs::read_to_string(lock).unwrap();
        assert!(
            lock.contains("name = \"sqlparser\"\nversion = \"0.62.0\""),
            "sqlparser was upgraded: bring UrsaDialect's methods up to date"
        );
    }
}
