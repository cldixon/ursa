//! SQL/PGQ pattern matching: `GRAPH_TABLE (g MATCH … COLUMNS (…))` (#296).
//!
//! Ursa's parser rewrites `GRAPH_TABLE ( body )` into `graph_table('body')`;
//! the relation planner hands the body here. [`parse`] reads it into a
//! [`Pattern`]; [`lower`] resolves each variable to one of the graph's element
//! tables and says what to join: a [`Lowered`] match, which the planner
//! builds as a logical plan (scans of the element tables, equality
//! conditions, the pattern's conditions and `COLUMNS`). DataFusion's
//! optimizer turns the equalities into hash joins.
//!
//! Supported:
//!
//! ```text
//! GRAPH_TABLE ( graph
//!   MATCH path [, path …]
//!   [WHERE condition]
//!   COLUMNS ( expression [AS name], … ) )
//!
//! path       := [var =] [selector] [mode [PATH | PATHS]] node (edge node)*
//! selector   := ANY SHORTEST | ALL SHORTEST | ANY [k] | SHORTEST k | ALL
//! mode       := WALK | TRAIL | SIMPLE | ACYCLIC
//! node       := ( [var] [:labels | IS labels] [WHERE condition] )
//! edge       := (-[ spec ]->  |  <-[ spec ]-  |  -[ spec ]-  |  ->  |  <-  |  -) [quantifier]
//! quantifier := * | + | ? | {n} | {m,n} | {m,} | {,n}
//! spec       := [var] [:labels | IS labels] [WHERE condition]
//! labels     := label [| label …] | %
//! ```
//!
//! Conditions and `COLUMNS` are SQL expressions over the variables
//! (`a.name`); each variable is a relation of that name. A label names the
//! element tables that carry it (a table's name is one of its labels); `a|b`
//! either label's, `%` and no label every table of the variable's kind (#412).
//! [`lower`] keeps the combinations of tables, one per variable, in which each
//! edge's table connects its nodes' tables, as its `REFERENCES` say, and
//! lowers each combination on its own: the planner joins them with `UNION
//! ALL`. When every variable has one table, there is one combination, lowered
//! as a pattern always was. A pattern of more than [`MAX_COMBINATIONS`] is
//! refused; one with none is refused too, as it can match nothing.
//!
//! Each variable reads its element table's properties: every column, or what
//! its labels' `PROPERTIES` clauses give, under their property names. An
//! undirected edge `-[e]-` matches both orientations of each edge (a self-loop
//! once): the match is a `UNION ALL` with one branch per orientation, so every
//! join stays an equality join.
//!
//! A quantified edge, and the edge of a path with a path variable, a selector
//! or a mode, is not joined: it is a [`Segment`], searched on the graph index
//! (see [`super::path_search`]), and joined to the nodes at its ends. A
//! condition in such an edge, `-[e WHERE e.amount > 100]->{1,3}`, is read of
//! each edge by itself, and every edge of the path must satisfy it. A path
//! with a variable, a selector or a mode is one edge between two nodes for
//! now, and its edge has one edge table; but a path variable alone over
//! several single edges, `p = (a)-[e]->(b)-[f]->(c)`, is no search at all:
//! the planner reads `vertices(p)`, `edges(p)` and `path_length(p)` from the
//! nodes and edges before the pattern is lowered, and the path is joined
//! like any other. Label expressions with `&`, `!` or
//! parentheses, and parenthesized path patterns, are refused with a message.
//!
//! ## Through the index
//!
//! A node is *bound* when a condition on it alone limits its key to values
//! the query names: `a.id = 7`, `a.id IN (1, 2)` or `a.id IN (SELECT …)`.
//! From a bound node, the fixed-length edges of its path are expanded
//! through the graph index too, one [`Segment`] of exactly one edge each,
//! outward from it: each segment starts from the keys the one before it
//! reached ([`Starts::After`]), so only the edges at the nodes reached are
//! read, never the whole edge table. A segment is a relation of edges as the
//! join's is, one row per edge row, so the rows are the same. A node whose
//! query reads only its key, at the end of a segment whose index's nodes are
//! that node's table's keys, is not joined to its table at all: its key is
//! the segment's column ([`Lowered::aliases`]). Edges stay joins when no node
//! is bound, when the query reads an edge's columns, or when
//! [`Usage::indexed`] does not list the edge table (its index could not be
//! kept between queries).

use std::collections::{BTreeMap, BTreeSet};

use datafusion::arrow::datatypes::{DataType, SchemaRef};
use datafusion::common::{Diagnostic, TableReference};
use datafusion::error::{DataFusionError, Result};
use datafusion::sql::sqlparser::dialect::GenericDialect;
use datafusion::sql::sqlparser::parser::Parser;
use datafusion::sql::sqlparser::tokenizer::{Location, Token, TokenWithSpan, Tokenizer};

use super::provenance::{self, PatternEdge};
use super::{EdgeTable, Label, Properties, PropertyGraph, VertexTable};

/// The table function Ursa's parser rewrites `GRAPH_TABLE ( … )` into.
pub const FUNCTION: &str = "graph_table";

/// What the planner names an unnamed node or edge of a path whose variable
/// is read from its nodes and edges (a path variable over several single
/// edges): `vertices(p)` reads its key, `edges(p)` its row. It is unnamed in
/// every message.
pub const PATH_ELEMENT: &str = "__ursa_path_";

/// The prefix of the name the planner gives the node at an end of an edge
/// searched over several edge tables (URSA-225): `__ursa_union_<n>_<node>`,
/// for the node written there. It is unnamed in every message.
pub const UNION_END: &str = "__ursa_union_";

/// Undirected edges allowed in one pattern: each doubles the query's branches.
const MAX_UNDIRECTED: usize = 3;

/// A parsed `GRAPH_TABLE` body.
#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    /// The graph's name, as written.
    pub graph: String,
    pub paths: Vec<PathPattern>,
    /// The pattern's `WHERE` condition, as written.
    pub condition: Option<String>,
    /// The `COLUMNS` list, as written (without its parentheses).
    pub columns: String,
    /// `ONE ROW PER VERTEX` or `ONE ROW PER STEP`, if written.
    pub rows: Option<Rows>,
}

/// `ONE ROW PER VERTEX (x)` and `ONE ROW PER STEP (x, e, y)`, with `IN (p)`
/// if written: a row for each vertex, or each step, of a path of the match,
/// in place of one row for the match.
#[derive(Debug, Clone, PartialEq)]
pub struct Rows {
    /// The variables: the vertex; or a step's first vertex, edge and second
    /// vertex.
    pub vars: Vec<String>,
    /// The path whose vertices or steps they are, when `IN` names it.
    pub path: Option<String>,
}

impl Rows {
    /// Whether it is `ONE ROW PER STEP`.
    pub fn step(&self) -> bool {
        self.vars.len() == 3
    }

    /// The clause, as messages name it.
    pub fn clause(&self) -> &'static str {
        match self.step() {
            true => "ONE ROW PER STEP",
            false => "ONE ROW PER VERTEX",
        }
    }
}

/// One path of a `MATCH`: `[p =] [selector] [mode] (a)-[e]->…(b)`.
#[derive(Debug, Clone, PartialEq)]
pub struct PathPattern {
    /// The path variable, `p` in `p = …`.
    pub var: Option<String>,
    pub selector: Selector,
    pub mode: Mode,
    /// Nodes and edges alternate, starting and ending with a node.
    pub elements: Vec<Element>,
}

/// Which of a pair of nodes' paths a path keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd)]
pub enum Selector {
    /// No selector (or `ALL`): every path.
    All,
    /// `ANY SHORTEST`, `ANY`, `ANY k` and `SHORTEST k`: the `k` shortest
    /// paths, the first by edge row among paths as short (see [`super::path_search`]).
    Shortest(u32),
    /// `ALL SHORTEST`: every path as short as the shortest.
    AllShortest,
    /// `ANY CHEAPEST`: one path whose edges' `COST`s add up to the least.
    Cheapest,
}

/// Which walks a path may be (SQL/PGQ's path modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd)]
pub enum Mode {
    /// Any walk: nodes and edges may repeat (the default).
    Walk,
    /// No edge twice.
    Trail,
    /// No node twice, except that the last may be the first.
    Simple,
    /// No node twice.
    Acyclic,
}

/// An edge's quantifier: how many times it repeats, `{min,max}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd)]
pub struct Quantifier {
    pub min: u32,
    /// `None`: no upper bound.
    pub max: Option<u32>,
}

impl Quantifier {
    /// An edge without a quantifier: exactly once.
    pub const ONCE: Quantifier = Quantifier {
        min: 1,
        max: Some(1),
    };
}

/// One element of a path: nodes and edges alternate, starting with a node.
#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    Node(Spec),
    /// An edge, with its quantifier if it has one.
    Edge(Spec, Direction, Option<Quantifier>),
}

/// A node or edge: `[var] [:label[|label…]] [WHERE condition]`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spec {
    pub var: Option<String>,
    /// The labels as written, `:a|b`: the element is a row of any table with
    /// one of them. Empty: no label, so any table of its kind. `%` is any
    /// label (#412).
    pub labels: Vec<String>,
    pub condition: Option<String>,
    /// An edge's `COST`, as written: what `ANY CHEAPEST` adds up.
    pub cost: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd)]
pub enum Direction {
    /// `-[e]->`: from the node on the left to the node on the right.
    Right,
    /// `<-[e]-`: from the node on the right to the node on the left.
    Left,
    /// `-[e]-`: either way.
    Any,
}

/// The message of the [`Diagnostic`] a `GRAPH_TABLE` body's syntax error
/// carries: its span is the token the parser stopped at, in the body's text
/// (lines and columns from 1). `ursa-sql` finds the body in the statement
/// again to show it there (URSA-24).
pub const BODY_DIAGNOSTIC: &str = "in GRAPH_TABLE";

fn pattern_err<T>(message: impl Into<String>) -> Result<T> {
    Err(DataFusionError::Plan(format!(
        "in GRAPH_TABLE: {}",
        message.into()
    )))
}

/// The body's tokens, without whitespace and comments, with their byte ranges.
struct Tokens<'a> {
    text: &'a str,
    tokens: Vec<(Token, usize, usize)>,
    at: usize,
}

impl<'a> Tokens<'a> {
    fn new(text: &'a str) -> Result<Self> {
        let tokens = Tokenizer::new(&GenericDialect {}, text)
            .tokenize_with_location()
            .map_err(|e| DataFusionError::Plan(format!("in GRAPH_TABLE: {e}")))?;
        let tokens = tokens
            .into_iter()
            .filter(|t| !matches!(t.token, Token::Whitespace(_)))
            .map(|TokenWithSpan { token, span }| {
                let start = offset(text, span.start).unwrap_or(text.len());
                let end = offset(text, span.end).unwrap_or(text.len());
                (token, start, end)
            })
            .filter(|(token, _, _)| *token != Token::EOF)
            .collect();
        Ok(Self {
            text,
            tokens,
            at: 0,
        })
    }

    /// `e`, with the token the parser stopped at (or the end of the body)
    /// as its [`BODY_DIAGNOSTIC`]'s span, unless it has one.
    fn mark(&self, e: DataFusionError) -> DataFusionError {
        let (start, end) = match self.tokens.get(self.at) {
            Some((_, start, end)) => (*start, *end),
            None => (self.text.len(), self.text.len()),
        };
        self.mark_bytes(e, start, end)
    }

    /// `e`, with bytes `start..end` of the body as its [`BODY_DIAGNOSTIC`]'s
    /// span, unless it has one.
    fn mark_bytes(&self, e: DataFusionError, start: usize, end: usize) -> DataFusionError {
        if e.diagnostic().is_some_and(|d| d.message == BODY_DIAGNOSTIC) {
            return e;
        }
        let at = |offset: usize| {
            let before = &self.text[..offset];
            let line = before.matches('\n').count() + 1;
            let line_start = before.rfind('\n').map_or(0, |i| i + 1);
            let column = before[line_start..].chars().count() + 1;
            datafusion::common::Location {
                line: line as u64,
                column: column as u64,
            }
        };
        let span = datafusion::common::Span::new(at(start), at(end));
        e.with_diagnostic(Diagnostic::new_error(BODY_DIAGNOSTIC, Some(span)))
    }

    fn peek(&self, n: usize) -> Option<&Token> {
        self.tokens.get(self.at + n).map(|(t, _, _)| t)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).map(|(t, _, _)| t.clone());
        self.at += 1;
        token
    }

    fn is_word(&self, n: usize, word: &str) -> bool {
        matches!(self.peek(n), Some(Token::Word(w)) if w.quote_style.is_none() && w.value.eq_ignore_ascii_case(word))
    }

    /// Whether a `KEEP` or `ONE ROW PER` clause starts at the next token: the
    /// word, not a property of that name (`a.keep`).
    fn starts_clause(&self) -> bool {
        let after_period = self.at > 0 && self.tokens[self.at - 1].0 == Token::Period;
        !after_period
            && (self.is_word(0, "KEEP") || (self.is_word(0, "ONE") && self.is_word(1, "ROW")))
    }

    /// The text of token `i`, as written.
    fn raw(&self, i: usize) -> &'a str {
        match self.tokens.get(i) {
            Some((_, start, end)) => &self.text[*start..*end],
            None => "",
        }
    }

    fn eat(&mut self, token: &Token) -> bool {
        if self.peek(0) == Some(token) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    /// What the next token is, for an error: "'x' (at character 12)" or "the end".
    fn found(&self) -> String {
        match self.tokens.get(self.at) {
            Some((token, start, _)) => {
                format!("'{token}' (at character {} of the pattern)", start + 1)
            }
            None => "the end".to_string(),
        }
    }

    fn expect(&mut self, token: &Token, what: &str) -> Result<()> {
        if self.eat(token) {
            Ok(())
        } else {
            pattern_err(format!("expected {what}, found {}", self.found()))
        }
    }

    /// An identifier: an unquoted word (normalized as DataFusion normalizes
    /// identifiers: lower-cased) or a quoted one (kept).
    fn identifier(&mut self, what: &str) -> Result<String> {
        match self.peek(0) {
            Some(Token::Word(w)) => {
                let name = match w.quote_style {
                    Some(_) => w.value.clone(),
                    None => w.value.to_lowercase(),
                };
                self.at += 1;
                Ok(name)
            }
            _ => pattern_err(format!("expected {what}, found {}", self.found())),
        }
    }

    /// The text from the current token up to (not including) the first token
    /// at bracket depth 0 for which `stop` holds; the tokens are consumed.
    fn text_until(&mut self, stop: impl Fn(&Self, usize) -> bool) -> Option<String> {
        let start = self.at;
        let mut depth = 0i32;
        while self.at < self.tokens.len() {
            let token = &self.tokens[self.at].0;
            if depth == 0 && stop(self, 0) {
                break;
            }
            match token {
                Token::LParen | Token::LBracket => depth += 1,
                Token::RParen | Token::RBracket => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            self.at += 1;
        }
        if self.at == start {
            return None;
        }
        let from = self.tokens[start].1;
        let to = self.tokens[self.at - 1].2;
        Some(self.text[from..to].trim().to_string())
    }

    /// [`Self::text_until`], for text that is SQL: a condition or the
    /// `COLUMNS` list. Text left over after it is an error (#409): SQL's
    /// parser stops at the first token it cannot use, so `WHERE a.id = 0
    /// b.id = 3` would otherwise run as `WHERE a.id = 0`.
    fn sql_until(
        &mut self,
        sql: Sql,
        stop: impl Fn(&Self, usize) -> bool,
    ) -> Result<Option<String>> {
        let first = self.at;
        let from = self.tokens.get(self.at).map(|(_, start, _)| *start);
        let checked = self
            .text_until(stop)
            .map(|t| graph_predicates(&t))
            .transpose()
            .and_then(|text| {
                if let (Some(text), Some(from)) = (&text, from) {
                    check_sql(text, from, sql)?;
                }
                Ok(text)
            });
        // An error in the SQL is somewhere in it: mark all of it.
        checked.map_err(|e| match (from, self.at.checked_sub(1)) {
            (Some(from), Some(last)) if last >= first => {
                self.mark_bytes(e, from, self.tokens[last].2)
            }
            _ => e,
        })
    }
}

/// The function `x IS [NOT] LABELED l` is rewritten to, as
/// `__ursa_is_labeled(x, 'l')`; the planner replaces it with `TRUE` or
/// `FALSE` once it knows `x`'s table.
pub const IS_LABELED: &str = "__ursa_is_labeled";
/// The function `a IS [NOT] SOURCE OF e` is rewritten to.
pub const IS_SOURCE: &str = "__ursa_is_source";
/// The function `a IS [NOT] DESTINATION OF e` is rewritten to.
pub const IS_DESTINATION: &str = "__ursa_is_destination";

/// `text`, a condition or `COLUMNS` list, with SQL/PGQ's predicates that SQL
/// cannot parse rewritten to function calls: `x IS [NOT] LABELED l`, `a IS
/// [NOT] SOURCE OF e` and `a IS [NOT] DESTINATION OF e`. The planner
/// replaces the calls, as it does `SAME` and `ALL_DIFFERENT`.
fn graph_predicates(text: &str) -> Result<String> {
    let Ok(tokens) = Tokenizer::new(&GenericDialect {}, text).tokenize_with_location() else {
        return Ok(text.to_string());
    };
    let tokens: Vec<(Token, usize, usize)> = tokens
        .into_iter()
        .filter(|t| !matches!(t.token, Token::Whitespace(_) | Token::EOF))
        .filter_map(|TokenWithSpan { token, span }| {
            Some((token, offset(text, span.start)?, offset(text, span.end)?))
        })
        .collect();
    let word = |i: usize, w: &str| matches!(tokens.get(i), Some((Token::Word(x), _, _)) if x.quote_style.is_none() && x.value.eq_ignore_ascii_case(w));
    let name = |i: usize| match tokens.get(i) {
        Some((Token::Word(w), start, end)) => Some((w, &text[*start..*end])),
        _ => None,
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < tokens.len() {
        let variable = name(i).filter(|_| i == 0 || tokens[i - 1].0 != Token::Period);
        let (Some((_, var)), true) = (variable, word(i + 1, "IS")) else {
            i += 1;
            continue;
        };
        let mut j = i + 2;
        let negated = word(j, "NOT");
        if negated {
            j += 1;
        }
        let call = if word(j, "LABELED") {
            // A label, or labels joined with `|`: labeled with any of them.
            let mut calls = Vec::new();
            j += 1;
            loop {
                let Some((label, _)) = name(j) else {
                    return pattern_err(format!(
                        "{var} IS LABELED needs a label, as {var} IS LABELED person"
                    ));
                };
                let label = match label.quote_style {
                    Some(_) => label.value.clone(),
                    None => label.value.to_lowercase(),
                };
                calls.push(format!(
                    "{IS_LABELED}({var}, '{}')",
                    label.replace('\'', "''")
                ));
                j += 1;
                if !matches!(tokens.get(j).map(|t| &t.0), Some(Token::Pipe)) {
                    break;
                }
                j += 1;
            }
            if matches!(
                tokens.get(j).map(|t| &t.0),
                Some(Token::Ampersand | Token::ExclamationMark | Token::Mod)
            ) {
                return pattern_err(LABEL_EXPRESSIONS);
            }
            match calls.len() {
                1 => calls.remove(0),
                _ => format!("({})", calls.join(" OR ")),
            }
        } else if (word(j, "SOURCE") || word(j, "DESTINATION")) && word(j + 1, "OF") {
            let function = match word(j, "SOURCE") {
                true => IS_SOURCE,
                false => IS_DESTINATION,
            };
            let Some((_, edge)) = name(j + 2) else {
                return pattern_err(format!(
                    "IS SOURCE OF and IS DESTINATION OF take an edge variable, as {var} IS SOURCE OF e"
                ));
            };
            j += 3;
            format!("{function}({var}, {edge})")
        } else {
            i += 1;
            continue;
        };
        out.push_str(&text[copied..tokens[i].1]);
        match negated {
            true => out.push_str(&format!("(NOT {call})")),
            false => out.push_str(&call),
        }
        copied = tokens[j - 1].2;
        i = j;
    }
    out.push_str(&text[copied..]);
    Ok(out)
}

/// The refusal of a label expression Ursa does not read (#412).
const LABEL_EXPRESSIONS: &str =
    "label expressions with &, ! or parentheses are not supported yet; use one label, or several joined with |, as (a:person|school) (#412)";

/// `%` in a label expression: any label, so any table of the element's kind.
pub const ANY_LABEL: &str = "%";

/// What a piece of a pattern's text is, as SQL.
#[derive(Clone, Copy)]
enum Sql {
    /// A `WHERE` condition: one expression.
    Condition,
    /// The `COLUMNS` list: select items.
    Columns,
}

/// Refuse `text`, which starts at byte `from` of the pattern, when it is
/// `sql` followed by something else. A syntax error in the SQL itself is
/// left to the planner, which reports it when it parses the text.
fn check_sql(text: &str, from: usize, sql: Sql) -> Result<()> {
    let dialect = crate::UrsaDialect::default();
    let Ok(mut parser) = Parser::new(&dialect).try_with_sql(text) else {
        return Ok(());
    };
    let parsed = match sql {
        Sql::Condition => parser.parse_expr().is_ok(),
        Sql::Columns => parser
            .parse_comma_separated(Parser::parse_select_item)
            .is_ok(),
    };
    if !parsed {
        return Ok(());
    }
    let next = parser.peek_token();
    if next.token == Token::EOF {
        return Ok(());
    }
    if let Some(clause) = unsupported_clause(&next.token, &parser.peek_nth_token(1).token) {
        return pattern_err(clause);
    }
    let read = offset(text, next.span.start).unwrap_or(text.len());
    let (after, hint) = match sql {
        Sql::Condition => ("the WHERE condition", "join conditions with AND or OR"),
        Sql::Columns => ("the COLUMNS item", "separate items with commas"),
    };
    pattern_err(format!(
        "unexpected '{}' (at character {} of the pattern) after {after} '{}'; {hint}",
        next.token,
        from + read + 1,
        text[..read].trim_end()
    ))
}

/// The refusal of a pattern clause written where it does not go, if `token`
/// (and the token after it, `next`) starts one: `KEEP …` or `ONE ROW PER …`
/// inside a node or an edge, or in `COLUMNS`.
fn unsupported_clause(token: &Token, next: &Token) -> Option<&'static str> {
    let is = |token: &Token, word: &str| matches!(token, Token::Word(w) if w.quote_style.is_none() && w.value.eq_ignore_ascii_case(word));
    if is(token, "KEEP") {
        Some(
            "KEEP goes after the whole pattern, before WHERE and COLUMNS, as MATCH (a)-[e]->*(b) KEEP ANY SHORTEST WHERE a.id = 0",
        )
    } else if is(token, "ONE") && is(next, "ROW") {
        Some(
            "ONE ROW PER goes after the pattern and its WHERE, before COLUMNS, as MATCH (a)-[e]->(b) ONE ROW PER MATCH COLUMNS (a.id)",
        )
    } else {
        None
    }
}

/// The byte offset of a tokenizer location in `text`.
fn offset(text: &str, at: Location) -> Option<usize> {
    if at.line == 0 || at.column == 0 {
        return None;
    }
    let mut line_start = 0;
    for _ in 1..at.line {
        line_start += text[line_start..].find('\n')? + 1;
    }
    let column = usize::try_from(at.column - 1).ok()?;
    let line = &text[line_start..];
    match line.char_indices().nth(column) {
        Some((o, _)) => Some(line_start + o),
        None if line.chars().count() == column => Some(text.len()),
        None => None,
    }
}

/// Parse a `GRAPH_TABLE` body: `graph MATCH … [WHERE …] COLUMNS (…)`.
pub fn parse(body: &str) -> Result<Pattern> {
    let mut t = Tokens::new(body)?;
    let parsed = parse_tokens(&mut t);
    parsed.map_err(|e| t.mark(e))
}

/// [`parse`], over the body's tokens.
fn parse_tokens(t: &mut Tokens<'_>) -> Result<Pattern> {
    let graph = t.identifier("the graph's name")?;
    if !t.is_word(0, "MATCH") {
        return pattern_err(format!(
            "expected MATCH after the graph's name, found {}",
            t.found()
        ));
    }
    t.next();
    let mut paths = vec![parse_path(t)?];
    while t.eat(&Token::Comma) {
        paths.push(parse_path(t)?);
    }
    // KEEP, WHERE and ONE ROW PER, each at most once. The standard puts them
    // in that order; another order is read the same.
    let mut condition = None;
    let mut keep: Option<(Selector, Mode)> = None;
    let mut rows = false;
    let mut per: Option<Rows> = None;
    loop {
        if t.is_word(0, "WHERE") {
            if condition.is_some() {
                return pattern_err("a pattern takes one WHERE; join its conditions with AND");
            }
            t.next();
            condition = t.sql_until(Sql::Condition, |t, _| {
                t.is_word(0, "COLUMNS") || t.starts_clause()
            })?;
            if condition.is_none() {
                return pattern_err("WHERE needs a condition");
            }
        } else if t.is_word(0, "KEEP") {
            if keep.is_some() {
                return pattern_err("a pattern takes one KEEP");
            }
            t.next();
            let before = t.at;
            let prefix = parse_prefix(t)?;
            if t.at == before {
                return pattern_err(format!(
                    "KEEP takes a path selector or path mode, as KEEP ANY SHORTEST or KEEP TRAIL; found {}",
                    t.found()
                ));
            }
            keep = Some(prefix);
        } else if t.is_word(0, "ONE") && t.is_word(1, "ROW") {
            if rows {
                return pattern_err("a pattern takes one ONE ROW PER clause");
            }
            t.next();
            t.next();
            if !t.is_word(0, "PER") {
                return pattern_err(format!("expected PER after ONE ROW, found {}", t.found()));
            }
            t.next();
            if t.is_word(0, "VERTEX") || t.is_word(0, "STEP") {
                per = Some(parse_rows(t)?);
                rows = true;
                continue;
            }
            if !t.is_word(0, "MATCH") {
                return pattern_err(format!(
                    "expected MATCH, VERTEX or STEP after ONE ROW PER, found {}",
                    t.found()
                ));
            }
            t.next();
            rows = true;
        } else {
            break;
        }
    }
    if let Some((selector, mode)) = keep {
        // KEEP is the selector or mode written before every path.
        for path in &mut paths {
            if (selector != Selector::All && path.selector != Selector::All)
                || (mode != Mode::Walk && path.mode != Mode::Walk)
            {
                return pattern_err(
                    "the path has a selector or path mode both before it and in KEEP; write it once",
                );
            }
            if selector != Selector::All {
                path.selector = selector;
            }
            if mode != Mode::Walk {
                path.mode = mode;
            }
        }
    }
    let columns = if t.is_word(0, "COLUMNS") {
        t.next();
        t.expect(&Token::LParen, "'(' after COLUMNS")?;
        let Some(columns) = t.sql_until(Sql::Columns, |_, _| false)? else {
            return pattern_err("COLUMNS (…) lists nothing");
        };
        t.expect(&Token::RParen, "')' to close COLUMNS")?;
        if t.peek(0).is_some() {
            return pattern_err(format!("unexpected {} after COLUMNS (…)", t.found()));
        }
        match (columns.as_str(), &per) {
            ("*", Some(rows)) => properties_of(rows.vars.iter().map(String::as_str)),
            ("*", None) => all_properties(&paths, "COLUMNS (*)")?,
            _ => columns,
        }
    } else if t.peek(0).is_none() {
        match &per {
            Some(rows) => properties_of(rows.vars.iter().map(String::as_str)),
            None => all_properties(&paths, "a GRAPH_TABLE without COLUMNS")?,
        }
    } else {
        if let Some(token) = t.peek(0) {
            if let Some(clause) = unsupported_clause(token, t.peek(1).unwrap_or(&Token::EOF)) {
                return pattern_err(clause);
            }
        }
        return pattern_err(format!(
            "expected ',', WHERE or COLUMNS after the pattern, found {}",
            t.found()
        ));
    };
    Ok(Pattern {
        graph,
        paths,
        condition,
        columns,
        rows: per,
    })
}

/// `VERTEX (x) [IN (p)]` or `STEP (x, e, y) [IN (p)]`, after `ONE ROW PER`.
fn parse_rows(t: &mut Tokens<'_>) -> Result<Rows> {
    let step = t.is_word(0, "STEP");
    t.next();
    let (clause, form) = match step {
        true => ("ONE ROW PER STEP", "ONE ROW PER STEP (x, e, y)"),
        false => ("ONE ROW PER VERTEX", "ONE ROW PER VERTEX (x)"),
    };
    if t.peek(0) != Some(&Token::LParen) {
        return pattern_err(format!(
            "{clause} names its variables, as {form}; found {}",
            t.found()
        ));
    }
    t.next();
    let mut vars = vec![t.identifier("a variable")?];
    while t.eat(&Token::Comma) {
        vars.push(t.identifier("a variable")?);
    }
    t.expect(&Token::RParen, "')' after the variables")?;
    if vars.len() != if step { 3 } else { 1 } {
        return pattern_err(match step {
            true => "ONE ROW PER STEP takes three variables, a step's first vertex, its edge and its second vertex, as ONE ROW PER STEP (x, e, y)",
            false => "ONE ROW PER VERTEX takes one variable, as ONE ROW PER VERTEX (x)",
        });
    }
    for (i, var) in vars.iter().enumerate() {
        if vars[..i].contains(var) {
            return pattern_err(format!("{clause} names '{var}' twice"));
        }
    }
    let mut path = None;
    if t.is_word(0, "IN") {
        t.next();
        t.expect(&Token::LParen, "'(' after IN")?;
        path = Some(t.identifier("a path variable")?);
        if t.eat(&Token::Comma) {
            return pattern_err(format!("{clause} … IN takes one path for now, as IN (p)"));
        }
        t.expect(&Token::RParen, "')' after the path variable")?;
    }
    Ok(Rows { vars, path })
}

/// `"a".*, "b".*`: every property of each of `vars`.
fn properties_of<'a>(vars: impl Iterator<Item = &'a str>) -> String {
    vars.map(|v| format!("\"{}\".*", v.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `COLUMNS (*)`, and `COLUMNS` left out: every property of each named node
/// and edge, in the order they first appear (`a.*, k.*, b.*`). An edge that
/// stands for several edges (quantified, or in a path searched as a whole)
/// has no properties to return, so it is left out. `what` names the form,
/// for the error when nothing is named.
fn all_properties(paths: &[PathPattern], what: &str) -> Result<String> {
    let mut vars: Vec<&str> = Vec::new();
    for path in paths {
        let whole = path.var.is_some() || path.selector != Selector::All || path.mode != Mode::Walk;
        for element in &path.elements {
            let var = match element {
                Element::Node(spec) => spec.var.as_deref(),
                Element::Edge(spec, _, quantifier) => match whole || quantifier.is_some() {
                    true => None,
                    false => spec.var.as_deref(),
                },
            };
            if let Some(var) = var {
                if !vars.contains(&var) {
                    vars.push(var);
                }
            }
        }
    }
    if vars.is_empty() {
        return pattern_err(format!(
            "{what} returns the properties of the pattern's named nodes and edges, and it names none; name one, as (a:person), or list what to return, as COLUMNS (a.id)"
        ));
    }
    Ok(properties_of(vars.into_iter()))
}

/// A path: `[p =] [selector] [mode [PATH | PATHS]]`, then a node, then edges
/// and nodes.
fn parse_path(t: &mut Tokens) -> Result<PathPattern> {
    let var = if matches!(t.peek(0), Some(Token::Word(_))) && t.peek(1) == Some(&Token::Eq) {
        let var = t.identifier("a path variable")?;
        t.next();
        Some(var)
    } else {
        None
    };
    let (selector, mode) = parse_prefix(t)?;
    if t.peek(0) == Some(&Token::LParen) && t.peek(1) == Some(&Token::LParen) {
        return pattern_err(
            "parenthesized path patterns, as ((a)-[e]->(b))*, are not supported yet; quantify an edge instead, as (a)-[e]->*(b)",
        );
    }
    let mut elements = vec![Element::Node(parse_node(t)?)];
    while let Some((spec, direction, quantifier)) = parse_edge(t)? {
        elements.push(Element::Edge(spec, direction, quantifier));
        elements.push(Element::Node(parse_node(t)?));
    }
    Ok(PathPattern {
        var,
        selector,
        mode,
        elements,
    })
}

/// A path's prefix, `[selector] [mode] [PATH | PATHS]`, every part optional;
/// also what `KEEP` takes.
fn parse_prefix(t: &mut Tokens) -> Result<(Selector, Mode)> {
    let selector = parse_selector(t)?;
    let mode = if t.is_word(0, "WALK") {
        Some(Mode::Walk)
    } else if t.is_word(0, "TRAIL") {
        Some(Mode::Trail)
    } else if t.is_word(0, "SIMPLE") {
        Some(Mode::Simple)
    } else if t.is_word(0, "ACYCLIC") {
        Some(Mode::Acyclic)
    } else {
        None
    };
    if mode.is_some() {
        t.next();
    }
    if t.is_word(0, "PATH") || t.is_word(0, "PATHS") {
        t.next();
    }
    Ok((selector, mode.unwrap_or(Mode::Walk)))
}

/// `ANY SHORTEST`, `ALL SHORTEST`, `ANY [k]`, `SHORTEST k`, `ALL`, or none.
fn parse_selector(t: &mut Tokens) -> Result<Selector> {
    let count = |t: &mut Tokens, what: &str| -> Result<Option<u32>> {
        let Some(Token::Number(n, _)) = t.peek(0) else {
            return Ok(None);
        };
        let k = n.parse::<u32>().ok().filter(|&k| k > 0).ok_or_else(|| {
            DataFusionError::Plan(format!(
                "in GRAPH_TABLE: {what} takes a whole number of paths above 0; got {n}"
            ))
        })?;
        t.next();
        Ok(Some(k))
    };
    if t.is_word(1, "CHEAPEST") || t.is_word(2, "CHEAPEST") || t.is_word(0, "CHEAPEST") {
        if t.is_word(0, "ANY") && t.is_word(1, "CHEAPEST") {
            t.next();
            t.next();
            if !matches!(t.peek(0), Some(Token::Number(..))) {
                return Ok(Selector::Cheapest);
            }
        }
        return pattern_err(
            "of the cheapest paths there is ANY CHEAPEST, one path of the least total cost, as ANY CHEAPEST (a)-[e COST e.weight]->*(b); ALL CHEAPEST and the k cheapest are not supported yet",
        );
    }
    if t.is_word(0, "ANY") && t.is_word(1, "SHORTEST") {
        t.next();
        t.next();
        if matches!(t.peek(0), Some(Token::Number(..))) {
            return pattern_err(
                "ANY SHORTEST keeps one path; for several, write SHORTEST k, as SHORTEST 3",
            );
        }
        return Ok(Selector::Shortest(1));
    }
    if t.is_word(0, "ALL") && t.is_word(1, "SHORTEST") {
        t.next();
        t.next();
        return Ok(Selector::AllShortest);
    }
    if t.is_word(0, "ANY") {
        t.next();
        return Ok(Selector::Shortest(count(t, "ANY")?.unwrap_or(1)));
    }
    if t.is_word(0, "SHORTEST") {
        t.next();
        let Some(k) = count(t, "SHORTEST")? else {
            return pattern_err(format!(
                "SHORTEST takes a number of paths, as SHORTEST 3; found {}",
                t.found()
            ));
        };
        if t.is_word(0, "GROUP") || t.is_word(0, "GROUPS") {
            return pattern_err(
                "SHORTEST k GROUP is not supported yet; use SHORTEST k or ALL SHORTEST",
            );
        }
        return Ok(Selector::Shortest(k));
    }
    if t.is_word(0, "ALL") {
        t.next();
    }
    Ok(Selector::All)
}

fn parse_node(t: &mut Tokens) -> Result<Spec> {
    t.expect(&Token::LParen, "'(' to start a node")?;
    let spec = parse_spec(t, None)?;
    t.expect(&Token::RParen, "')' to close the node")?;
    Ok(spec)
}

/// `[var] [:label | IS label] [WHERE condition]`, up to `close`.
/// `edge` is the edge's opening, `-` or `<-`, for an edge (closed by `]`);
/// `None` for a node (closed by `)`).
fn parse_spec(t: &mut Tokens, edge: Option<&str>) -> Result<Spec> {
    let close = &match edge {
        Some(_) => Token::RBracket,
        None => Token::RParen,
    };
    let start = t.at;
    let mut spec = Spec::default();
    if matches!(t.peek(0), Some(Token::Word(_))) && !t.is_word(0, "WHERE") && !t.is_word(0, "IS") {
        spec.var = Some(t.identifier("a variable")?);
    }
    if t.eat(&Token::Colon) || (t.is_word(0, "IS") && t.next().is_some()) {
        // A label, or a disjunction of labels, `a|b` (#412). `%` is any label.
        loop {
            match t.peek(0) {
                Some(Token::Mod) => {
                    t.next();
                    spec.labels.push(ANY_LABEL.to_string());
                }
                Some(Token::ExclamationMark | Token::Ampersand | Token::LParen) => {
                    return pattern_err(LABEL_EXPRESSIONS)
                }
                _ => spec.labels.push(t.identifier("a label")?),
            }
            if !t.eat(&Token::Pipe) {
                break;
            }
        }
        if matches!(
            t.peek(0),
            Some(Token::Ampersand | Token::ExclamationMark | Token::Mod | Token::LParen)
        ) {
            return pattern_err(LABEL_EXPRESSIONS);
        }
    }
    // Cypher habits: a property map, and a range inside an edge's brackets.
    let written = |t: &Tokens| {
        let last = t.at.checked_sub(1).and_then(|i| t.tokens.get(i));
        match (start < t.at, t.tokens.get(start), last) {
            (true, Some((_, from, _)), Some((_, _, to))) => t.text[*from..*to].to_string(),
            _ => String::new(),
        }
    };
    if t.peek(0) == Some(&Token::LBrace) {
        return pattern_err(property_map(t, &spec, &written(t), edge));
    }
    if let (Some(open), Some(Token::Mul)) = (edge, t.peek(0)) {
        return pattern_err(cypher_range(t, &written(t), open));
    }
    if t.is_word(0, "WHERE") {
        t.next();
        let close = close.clone();
        let costed = edge.is_some();
        spec.condition = t.sql_until(Sql::Condition, move |t, n| {
            t.peek(n) == Some(&close) || (costed && t.is_word(n, "COST"))
        })?;
        if spec.condition.is_none() {
            return pattern_err("WHERE needs a condition");
        }
    }
    if edge.is_some() && t.is_word(0, "COST") {
        t.next();
        let close = close.clone();
        spec.cost = t.sql_until(Sql::Condition, move |t, n| t.peek(n) == Some(&close))?;
        if spec.cost.is_none() {
            return pattern_err("COST needs what an edge costs, as COST e.weight");
        }
    }
    if t.peek(0) != Some(close) {
        return pattern_err(format!(
            "expected a variable, ':label', WHERE{} or '{close}', found {}",
            if edge.is_some() { ", COST" } else { "" },
            t.found()
        ));
    }
    Ok(spec)
}

/// The refusal of a Cypher property map, `(a:Person {name: 'Daniel'})`, at
/// the `{`: with the condition to write instead, when the map is simple.
/// `written` is the spec's text before the map; `edge`, the edge's opening.
fn property_map(t: &Tokens, spec: &Spec, written: &str, edge: Option<&str>) -> String {
    let var = spec
        .var
        .clone()
        .unwrap_or_else(|| if edge.is_some() { "e" } else { "a" }.to_string());
    let head = match spec.var {
        Some(_) => written.trim().to_string(),
        None => format!("{var}{}", written.trim()),
    };
    // The entries, `key: value`, up to the `}` that closes the map.
    let mut conditions = Vec::new();
    let mut i = t.at + 1;
    let simple = loop {
        let (Some(Token::Word(_)), Some(Token::Colon)) = (
            t.tokens.get(i).map(|x| &x.0),
            t.tokens.get(i + 1).map(|x| &x.0),
        ) else {
            break false;
        };
        let key = t.raw(i);
        let from = i + 2;
        let mut depth = 0i32;
        let mut j = from;
        while let Some((token, _, _)) = t.tokens.get(j) {
            match token {
                Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
                Token::RParen | Token::RBracket => depth -= 1,
                Token::RBrace if depth > 0 => depth -= 1,
                Token::RBrace | Token::Comma if depth == 0 => break,
                _ => {}
            }
            j += 1;
        }
        if j == from || j >= t.tokens.len() {
            break false;
        }
        let value = &t.text[t.tokens[from].1..t.tokens[j - 1].2];
        conditions.push(format!("{var}.{key} = {value}"));
        if t.tokens[j].0 == Token::RBrace {
            break true;
        }
        i = j + 1;
    };
    let (open, close) = match edge {
        Some(_) => ("[", "]"),
        None => ("(", ")"),
    };
    let example = match simple && !conditions.is_empty() {
        true => format!("{open}{head} WHERE {}{close}", conditions.join(" AND ")),
        false => format!("{open}{head} WHERE {var}.name = 'Daniel'{close}"),
    };
    format!("property maps ({{…}}) are Cypher; write the condition with WHERE, as {example}")
}

/// The refusal of a Cypher range inside an edge's brackets,
/// `-[k:knows*1..3]->`, at the `*`: with the quantifier to write after the
/// edge instead. `written` is the spec's text before the `*`; `open`, the
/// edge's opening.
fn cypher_range(t: &Tokens, written: &str, open: &str) -> String {
    // The range's text, up to the `]`.
    let mut j = t.at;
    while j < t.tokens.len() && t.tokens[j].0 != Token::RBracket {
        j += 1;
    }
    let close = match t.tokens.get(j + 1).map(|x| &x.0) {
        Some(Token::Arrow) => "->",
        _ if open == "<-" => "-",
        _ => "-",
    };
    let range: String = match j > t.at {
        true => t.text[t.tokens[t.at].1..t.tokens[j - 1].2]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect(),
        false => "*".to_string(),
    };
    let bounds = range.trim_start_matches('*');
    // Cypher's `*` is one or more edges; `*n` exactly n; `*m..n` m to n.
    let quantifier = match bounds.split_once("..") {
        None if bounds.is_empty() => Some("+".to_string()),
        None => bounds.parse::<u32>().ok().map(|n| format!("{{{n}}}")),
        Some((m, n)) => {
            let m = match m {
                "" => Some(1),
                m => m.parse::<u32>().ok(),
            };
            let n = match n {
                "" => Some(None),
                n => n.parse::<u32>().ok().map(Some),
            };
            match (m, n) {
                (Some(m), Some(Some(n))) => Some(format!("{{{m},{n}}}")),
                (Some(m), Some(None)) => Some(format!("{{{m},}}")),
                _ => None,
            }
        }
    };
    let quantifier = quantifier.unwrap_or_else(|| "{1,3}".to_string());
    format!(
        "{range} inside an edge's brackets is Cypher's range; in SQL/PGQ the quantifier follows the edge: write {open}[{}]{close}{quantifier}",
        written.trim()
    )
}

/// The refusal of an undirected edge written with `~`.
const TILDE_EDGES: &str =
    "Ursa's edges are directed; use -[e]- to follow them either way (~[e]~, <~[e]~, ~[e]~> and ~ are for undirected edges)";

/// An edge, if one is next: `-[…]->`, `<-[…]-`, `-[…]-`, `<-[…]->`, `->`,
/// `<-`, `-` or `<->`, and its quantifier, if it has one. `<-[…]->` and
/// `<->` are "left or right": every edge of an Ursa graph is directed, so
/// they mean `-[…]-` and `-`. Edges written with `~` (undirected) are
/// refused.
fn parse_edge(t: &mut Tokens) -> Result<Option<(Spec, Direction, Option<Quantifier>)>> {
    let edge = match (t.peek(0), t.peek(1)) {
        // Abbreviated edges.
        (Some(Token::Arrow), _) => {
            t.next();
            (Spec::default(), Direction::Right)
        }
        (Some(Token::TwoWayArrow), _) => {
            t.next();
            (Spec::default(), Direction::Any)
        }
        (Some(Token::Lt), Some(Token::Arrow)) => {
            t.next();
            t.next();
            (Spec::default(), Direction::Any)
        }
        (Some(Token::Lt), Some(Token::Minus)) if t.peek(2) != Some(&Token::LBracket) => {
            t.next();
            t.next();
            if t.eat(&Token::Gt) {
                (Spec::default(), Direction::Any)
            } else {
                (Spec::default(), Direction::Left)
            }
        }
        (Some(Token::Tilde), _) | (Some(Token::Lt), Some(Token::Tilde)) => {
            return pattern_err(TILDE_EDGES)
        }
        (Some(Token::Minus), Some(Token::LBracket)) => {
            t.next();
            t.next();
            let spec = parse_spec(t, Some("-"))?;
            t.expect(&Token::RBracket, "']' to close the edge")?;
            let direction = match t.next() {
                Some(Token::Arrow) => Direction::Right,
                // `- >`, as DuckPGQ also reads it.
                Some(Token::Minus) if t.peek(0) == Some(&Token::Gt) => {
                    t.next();
                    Direction::Right
                }
                Some(Token::Minus) => Direction::Any,
                Some(Token::LongArrow) => {
                    return pattern_err("expected '->' or '-' after ']', found '->>'")
                }
                Some(Token::Tilde) => return pattern_err(TILDE_EDGES),
                _ => {
                    t.at -= 1;
                    return pattern_err(format!(
                        "expected '->' or '-' after ']', found {}",
                        t.found()
                    ));
                }
            };
            (spec, direction)
        }
        (Some(Token::Lt), Some(Token::Minus)) => {
            t.next();
            t.next();
            t.expect(&Token::LBracket, "'[' after '<-'")?;
            let spec = parse_spec(t, Some("<-"))?;
            t.expect(&Token::RBracket, "']' to close the edge")?;
            let direction = match t.next() {
                // `<-[e]->`: left or right.
                Some(Token::Arrow) => Direction::Any,
                Some(Token::Minus) if t.eat(&Token::Gt) => Direction::Any,
                Some(Token::Minus) => Direction::Left,
                Some(Token::Tilde) => return pattern_err(TILDE_EDGES),
                _ => {
                    t.at -= 1;
                    return pattern_err(format!(
                        "expected '-' or '->' after ']', found {}",
                        t.found()
                    ));
                }
            };
            (spec, direction)
        }
        (Some(Token::Minus), _) => {
            t.next();
            (Spec::default(), Direction::Any)
        }
        _ => return Ok(None),
    };
    let quantifier = parse_quantifier(t)?;
    Ok(Some((edge.0, edge.1, quantifier)))
}

/// `*`, `+`, `?`, `{n}`, `{m,n}`, `{m,}`, `{,n}` or `{,}`, if one is next.
fn parse_quantifier(t: &mut Tokens) -> Result<Option<Quantifier>> {
    let q = |min, max| Ok(Some(Quantifier { min, max }));
    match t.peek(0) {
        Some(Token::Mul) => {
            t.next();
            q(0, None)
        }
        Some(Token::Plus) => {
            t.next();
            q(1, None)
        }
        Some(Token::Placeholder(p)) if p == "?" => {
            t.next();
            q(0, Some(1))
        }
        Some(Token::LBrace) => {
            t.next();
            let bound = |t: &mut Tokens| -> Result<Option<u32>> {
                match t.peek(0) {
                    Some(Token::Number(n, _)) => {
                        let n = n.parse::<u32>().map_err(|_| {
                            DataFusionError::Plan(format!(
                                "in GRAPH_TABLE: a quantifier's bounds are whole numbers from 0; got {n}"
                            ))
                        })?;
                        t.next();
                        Ok(Some(n))
                    }
                    _ => Ok(None),
                }
            };
            let min = bound(t)?;
            let max = if t.eat(&Token::Comma) {
                bound(t)?
            } else if min.is_some() {
                min
            } else {
                return pattern_err(format!(
                    "expected a number or ',' in the quantifier, found {}",
                    t.found()
                ));
            };
            t.expect(&Token::RBrace, "'}' to close the quantifier")?;
            let min = min.unwrap_or(0);
            if max.is_some_and(|max| max < min) {
                return pattern_err(format!(
                    "the quantifier's lower bound {min} is above its upper bound {}",
                    max.unwrap()
                ));
            }
            q(min, max)
        }
        _ => Ok(None),
    }
}

/// Where a vertex variable reads from.
#[derive(Debug, Clone, Copy)]
enum VertexSource<'g> {
    Table(&'g VertexTable),
    /// The graph's `nodes` table: a graph without vertex tables.
    Nodes,
}

/// One variable of the pattern.
#[derive(Debug, Default, Clone)]
struct Binding<'g> {
    is_edge: bool,
    /// Its labels as written (a disjunction); empty: none.
    labels: Vec<String>,
    vertex: Option<VertexSource<'g>>,
    edge: Option<&'g EdgeTable>,
    conditions: Vec<String>,
    /// An edge's `COST`.
    cost: Option<String>,
}

/// A table a variable can be a row of (#412).
#[derive(Debug, Clone, Copy)]
enum Table<'g> {
    Vertex(VertexSource<'g>),
    Edge(&'g EdgeTable),
}

impl<'g> Table<'g> {
    fn vertex(self) -> Option<&'g VertexTable> {
        match self {
            Table::Vertex(VertexSource::Table(v)) => Some(v),
            _ => None,
        }
    }

    fn edge(self) -> Option<&'g EdgeTable> {
        match self {
            Table::Edge(e) => Some(e),
            Table::Vertex(_) => None,
        }
    }

    /// Its element name, as messages say it.
    fn name(self) -> &'g str {
        match self {
            Table::Vertex(VertexSource::Table(v)) => v.name.as_str(),
            Table::Vertex(VertexSource::Nodes) => super::schema::NODES,
            Table::Edge(e) => e.name.as_str(),
        }
    }
}

/// One edge of the pattern, with its two ends.
#[derive(Debug, Clone)]
struct Step {
    left: String,
    edge: String,
    right: String,
    direction: Direction,
    /// The direction as written: `direction` is narrowed when only one
    /// orientation of an undirected edge fits its tables.
    written: Direction,
    quantifier: Option<Quantifier>,
    /// The path it is in.
    path: usize,
}

/// The most combinations of element tables one pattern may expand into: one
/// plan each, under a `UNION ALL` (#412).
pub const MAX_COMBINATIONS: usize = 64;

/// A column of a variable: (variable, column).
pub type VarColumn = (String, String);

/// What a variable reads: an element table (or the graph's `nodes` table),
/// all its columns or `columns` as (column, property name).
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub var: String,
    pub table: TableReference,
    /// `None`: every column, under its own name.
    pub columns: Option<Vec<(String, String)>>,
    /// Whether the match joins it: a node whose key is a segment's column
    /// ([`Lowered::aliases`]) is read only for its start keys, if at all.
    pub joined: bool,
    /// For a node of a vertex table: the table's element name and its key,
    /// which must identify one row (#411).
    pub vertex: Option<(String, String)>,
    /// Properties of another of the variable's tables that this one lacks,
    /// read as NULLs of these types (#412).
    pub nulls: Vec<(String, DataType)>,
}

/// A variable's columns, as [`Source::columns`] lists them.
type Columns = Option<Vec<(String, String)>>;

/// A condition the lowering adds.
#[derive(Debug, Clone, PartialEq)]
pub enum Join {
    Equal(VarColumn, VarColumn),
    /// Not equal: keeps a self-loop out of an undirected edge's reverse branch.
    NotEqual(VarColumn, VarColumn),
}

/// An edge searched on the graph index rather than joined: a quantified
/// edge, or the edge of a path with a path variable, a selector or a mode.
/// It is a relation of paths, named `var`, with the columns of
/// [`super::path_search`]: the path's first and last node, its length, and
/// its nodes and edges.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// The relation's name: the path variable, or an unnamed one.
    pub var: String,
    /// The path variable, if the path has one.
    pub path: Option<String>,
    /// The edge variable it searches (an unnamed edge's is `__ursa_…`).
    pub edge: String,
    /// The edge table, and its source and destination columns.
    pub edges: TableReference,
    pub source: String,
    pub destination: String,
    /// The node variables at its two ends, and their keys.
    pub start: String,
    pub start_key: VarColumn,
    pub end: String,
    pub end_key: VarColumn,
    pub direction: Direction,
    pub quantifier: Quantifier,
    pub selector: Selector,
    pub mode: Mode,
    /// A fixed-length edge expanded through the index, not a searched path.
    pub fixed: bool,
    pub starts: Starts,
    /// Whether the index's nodes are the start node's table's keys, so a
    /// start that is not a node of the index is no node at all.
    pub known_only: bool,
    /// The keys the last node can have, when they are known: the values its
    /// conditions name ([`Starts::Node`]: it is bound, see [`Usage::bound`]),
    /// or the keys an earlier segment reached. The search's targets.
    pub targets: Option<Starts>,
    /// The condition written in the edge, `-[e WHERE …]->*`, which every edge
    /// of a path must satisfy.
    pub condition: Option<EdgeCondition>,
    /// The edge table's properties, as [`Source::columns`] lists them: what
    /// an aggregate over the path's edges, `sum(e.amount)`, reads.
    pub properties: Option<Vec<(String, String)>>,
}

/// A condition on the edges of a searched path. It reads one edge, by
/// itself: the edge's own properties.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeCondition {
    /// The condition, as written.
    pub sql: String,
    /// The edge's properties, as [`Source::columns`] lists them.
    pub columns: Option<Vec<(String, String)>>,
    /// What an edge costs, as written, for `ANY CHEAPEST`.
    pub cost: Option<String>,
}

/// A pattern of three edges between three nodes, one for each pair, matched
/// on the graph index (URSA-80; see [`super::triangles`]): a relation named
/// `var` with a row per match, its columns the nodes' keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Triangle {
    pub var: String,
    /// The edge table, and its source and destination columns.
    pub edges: TableReference,
    pub source: String,
    pub destination: String,
    /// The nodes and their keys, in the order of the relation's columns.
    pub nodes: [(String, VarColumn); 3],
    /// The edges from each node to the next, the last back to the first.
    pub steps: [super::triangles::Step; 3],
}

/// What the query reads and binds, from its conditions and `COLUMNS`: what
/// decides which edges are expanded through the graph index (see the module
/// docs). The default plans joins, as a pattern was planned before.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    /// Whether the rest was found: if not, every edge is joined and every
    /// node too.
    pub enabled: bool,
    /// Per variable, the properties the query reads of it: `None` for all of
    /// them (`v.*`). A variable that is not listed is not read.
    pub reads: BTreeMap<String, Option<BTreeSet<String>>>,
    /// Per variable with a condition on it alone that limits a property to
    /// values the query names (`v.p = 1`, `v.p IN (…)`), those properties.
    pub bound: BTreeMap<String, BTreeSet<String>>,
    /// The edge tables whose index is kept between queries: the ones fixed
    /// edges may be expanded on. Empty: every edge is joined.
    pub indexed: BTreeSet<TableReference>,
    /// Whether a triangle may be matched by [`super::triangles`]: the
    /// session lets it, and no condition reads one variable alone (it may
    /// keep few of its rows, and a join then reads only what they meet).
    pub triangles: bool,
}

/// Where a segment's start nodes come from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Starts {
    /// The start node's keys that the conditions on it alone keep.
    Node,
    /// The keys an earlier segment reached: its last node's (`end`), or its
    /// first's.
    After { segment: usize, end: bool },
}

/// A node not joined to its table: its key is a segment's column.
#[derive(Debug, Clone, PartialEq)]
pub struct Alias {
    pub var: String,
    /// The segment column its key is.
    pub column: VarColumn,
}

/// A pattern resolved against a graph: what to scan and join.
#[derive(Debug, Clone, PartialEq)]
pub struct Lowered {
    /// One per variable, in order of appearance, except the edges searched as
    /// segments.
    pub sources: Vec<Source>,
    /// The edges searched on the graph index, joined to their end nodes in
    /// every branch. A segment's [`Starts::After`] names an earlier one.
    pub segments: Vec<Segment>,
    /// The whole pattern, when it is a triangle matched on the graph index:
    /// its edges are then neither joined nor segments.
    pub triangle: Option<Triangle>,
    /// The nodes whose sources are not joined: their keys are segment columns.
    pub aliases: Vec<Alias>,
    /// One per orientation of the undirected edges: the joins of each branch
    /// of the `UNION ALL` (one branch when every edge has a direction).
    pub branches: Vec<Vec<Join>>,
    /// Whether the match planned as joins would be a `UNION ALL`: it has an
    /// undirected fixed edge, joined or not.
    pub union: bool,
    /// The pattern's conditions as written: in elements, then after the paths.
    pub conditions: Vec<String>,
    /// The `COLUMNS` list as written.
    pub columns: String,
    /// What each variable is, for the result's field metadata
    /// ([`super::provenance`]): every named node, edge and path variable.
    pub variables: Vec<Variable>,
    /// The pattern's edges, in the order written, for the result's
    /// `ursa.pattern`.
    pub edges: Vec<PatternEdge>,
    /// When the pattern expands into several combinations of tables (#412):
    /// per named variable that is a row of several tables, the properties
    /// every one of them has with one type, in the first table's order. What
    /// `v.*` returns for it.
    pub shared: BTreeMap<String, Vec<String>>,
}

/// A pattern variable, as a result's field metadata describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub var: String,
    pub kind: VariableKind,
}

/// What a pattern variable binds.
#[derive(Debug, Clone, PartialEq)]
pub enum VariableKind {
    /// A node: its vertex table (element name), if the graph has one, and
    /// the property names of its key.
    Node {
        label: Option<String>,
        keys: Vec<String>,
    },
    /// An edge of the edge table `label`.
    Edge { label: String },
    /// A path over the edge table `edges`, between nodes of the vertex table
    /// `vertices`, if the graph has one.
    Path {
        edges: String,
        vertices: Option<String>,
    },
}

impl Lowered {
    /// The field metadata of `column` of the relation `relation` (a
    /// variable), if it is something a result should say: a node's key, a
    /// property, or a path's nodes, edges or elements.
    pub fn provenance(
        &self,
        graph: &str,
        relation: &str,
        column: &str,
    ) -> Option<BTreeMap<String, String>> {
        use super::path_search::{EDGES, ELEMENTS, VERTICES};
        let variable = self.variables.iter().find(|v| v.var == relation)?;
        let (role, label) = match &variable.kind {
            VariableKind::Node { label, keys } => match keys.iter().any(|k| k == column) {
                true => (provenance::ROLE_NODE, label.as_deref()),
                false => (provenance::ROLE_PROPERTY, label.as_deref()),
            },
            VariableKind::Edge { label } => (provenance::ROLE_PROPERTY, Some(label.as_str())),
            VariableKind::Path { edges, vertices } => match column {
                VERTICES => (provenance::ROLE_PATH_NODES, vertices.as_deref()),
                EDGES => (provenance::ROLE_PATH_EDGES, Some(edges.as_str())),
                ELEMENTS => (provenance::ROLE_PATH_ELEMENTS, None),
                _ => return None,
            },
        };
        let mut metadata = provenance::metadata(role, graph, label);
        metadata.insert(provenance::VAR.to_string(), relation.to_string());
        Some(metadata)
    }
}

/// Resolve `pattern` against `graph`: one [`Lowered`] match per combination
/// of element tables its variables can be rows of (#412), which the planner
/// joins with `UNION ALL`. A variable with a label is a row of the tables
/// that carry it (`a|b`: either); one without, of every table of its kind.
/// Combinations whose edge tables do not connect their nodes' tables are
/// left out. When every variable has one table there is one combination,
/// planned as before. `schema_of` gives a table's columns (for properties).
pub fn lower(
    pattern: &Pattern,
    graph: &PropertyGraph,
    schema_of: &dyn Fn(&TableReference) -> Result<SchemaRef>,
    usage: &Usage,
) -> Result<Vec<Lowered>> {
    // Collect the variables, naming anonymous ones.
    let mut bindings: BTreeMap<String, Binding> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut steps = Vec::new();
    let mut anonymous = 0;
    for (path_index, path) in pattern.paths.iter().enumerate() {
        // (left node, direction, edge, quantifier)
        let mut previous: Option<(String, Direction, String, Option<Quantifier>)> = None;
        for element in &path.elements {
            let (spec, is_edge) = match element {
                Element::Node(spec) => (spec, false),
                Element::Edge(spec, _, _) => (spec, true),
            };
            let var = match &spec.var {
                Some(v) => v.clone(),
                None => {
                    anonymous += 1;
                    format!("__ursa_{anonymous}")
                }
            };
            let binding = bindings.entry(var.clone()).or_insert_with(|| {
                order.push(var.clone());
                Binding {
                    is_edge,
                    ..Binding::default()
                }
            });
            if binding.is_edge != is_edge {
                return pattern_err(format!("'{var}' is used for both a node and an edge"));
            }
            if is_edge
                && (!binding.labels.is_empty()
                    || !binding.conditions.is_empty()
                    || steps.iter().any(|s: &Step| s.edge == var))
            {
                return pattern_err(format!(
                    "edge variable '{var}' appears twice; an edge variable binds one edge"
                ));
            }
            if !spec.labels.is_empty() {
                let set = |labels: &[String]| labels.iter().cloned().collect::<BTreeSet<String>>();
                if !binding.labels.is_empty() && set(&binding.labels) != set(&spec.labels) {
                    return pattern_err(format!(
                        "'{var}' has two labels, {} and {}",
                        binding.labels.join("|"),
                        spec.labels.join("|")
                    ));
                }
                binding.labels = spec.labels.clone();
            }
            binding.conditions.extend(spec.condition.clone());
            if spec.cost.is_some() {
                binding.cost = spec.cost.clone();
            }
            match element {
                Element::Node(_) => {
                    if let Some((left, direction, edge, quantifier)) = previous.take() {
                        steps.push(Step {
                            left,
                            edge,
                            right: var.clone(),
                            direction,
                            written: direction,
                            quantifier,
                            path: path_index,
                        });
                    }
                    previous = Some((var, Direction::Right, String::new(), None));
                }
                Element::Edge(_, direction, quantifier) => {
                    let (left, ..) = previous.take().expect("a path starts with a node");
                    previous = Some((left, *direction, var, *quantifier));
                }
            }
        }
    }

    // The tables each variable can be a row of: those its labels name, or
    // every table of its kind when it has none (#412).
    let mut candidates: BTreeMap<String, Vec<Table>> = BTreeMap::new();
    for (var, b) in &bindings {
        let any = b.labels.is_empty() || b.labels.iter().any(|l| l == ANY_LABEL);
        let named = b.labels.iter().filter(|l| *l != ANY_LABEL);
        let tables: Vec<Table> = if b.is_edge {
            for label in named {
                if !graph.edge_tables.iter().any(|e| e.answers_to(label)) {
                    return pattern_err(format!(
                        "graph '{}' has no edge table or edge label '{label}' (for '{}'); its edge tables are {}",
                        graph.name, shown(var), names(graph.edge_tables.iter().map(|e| e.name.as_str()))
                    ));
                }
            }
            if graph.edge_tables.is_empty() {
                return pattern_err(format!("graph '{}' has no edge tables", graph.name));
            }
            graph
                .edge_tables
                .iter()
                .filter(|e| any || b.labels.iter().any(|l| e.answers_to(l)))
                .map(Table::Edge)
                .collect()
        } else {
            for label in named {
                if !graph.vertex_tables.iter().any(|v| v.answers_to(label)) {
                    return pattern_err(format!(
                        "graph '{}' has no vertex table or vertex label '{label}' (for '{}'); its vertex tables are {}",
                        graph.name, shown(var), names(graph.vertex_tables.iter().map(|v| v.name.as_str()))
                    ));
                }
            }
            graph
                .vertex_tables
                .iter()
                .filter(|v| any || b.labels.iter().any(|l| v.answers_to(l)))
                .map(|v| Table::Vertex(VertexSource::Table(v)))
                .collect()
        };
        candidates.insert(var.clone(), tables);
    }
    // A graph without vertex tables: its nodes are the `nodes` table's.
    for (var, b) in &bindings {
        if !b.is_edge && graph.vertex_tables.is_empty() {
            if graph.default_pair().is_none() {
                return pattern_err(format!(
                    "graph '{}' has no vertex tables and several edge tables, so its nodes cannot be matched",
                    graph.name
                ));
            }
            candidates.insert(var.clone(), vec![Table::Vertex(VertexSource::Nodes)]);
        }
    }

    // Every combination of tables, one per variable, that the edges'
    // REFERENCES allow: an edge binds only between the vertex tables its
    // edge table connects (#410).
    let combinations = combinations(graph, &order, &steps, &candidates, MAX_COMBINATIONS);
    if combinations.len() > MAX_COMBINATIONS {
        let open: Vec<String> = order
            .iter()
            .filter(|v| candidates[*v].len() > 1)
            .map(|v| format!("{} ({})", shown(v), candidates[v].len()))
            .collect();
        return pattern_err(format!(
            "the pattern can match more than {MAX_COMBINATIONS} combinations of element tables, one plan each; give its variables labels so fewer tables fit, as (a:person) or -[e:knows]-> (variables over several tables: {}) (#412)",
            open.join(", ")
        ));
    }
    if combinations.is_empty() {
        return pattern_err(no_combination(graph, &bindings, &steps, &candidates));
    }
    // A searched edge (quantified, or the edge of a path searched as a whole)
    // runs on one edge table's index.
    for step in &steps {
        let path = &pattern.paths[step.path];
        let whole = path.var.is_some() || path.selector != Selector::All || path.mode != Mode::Walk;
        if !whole && step.quantifier.is_none() {
            continue;
        }
        let at = order
            .iter()
            .position(|v| v == &step.edge)
            .expect("a variable");
        let mut tables: Vec<&str> = combinations.iter().map(|c| c[at].name()).collect();
        tables.sort();
        tables.dedup();
        if tables.len() > 1 {
            return pattern_err(format!(
                "{} is quantified or in a searched path, and it can be an edge of {}; a path search runs over one edge table for now, so give it a label, as -[{}:{}]->* (#412)",
                describe_var(&step.edge, true),
                tables.join(" or "),
                if step.edge.starts_with("__ursa_") { "" } else { step.edge.as_str() },
                tables[0]
            ));
        }
    }

    let mut lowered = Vec::new();
    for combination in &combinations {
        let mut bindings = bindings.clone();
        for (var, table) in order.iter().zip(combination) {
            let b = bindings.get_mut(var).expect("a variable");
            match table {
                Table::Vertex(source) => b.vertex = Some(*source),
                Table::Edge(e) => b.edge = Some(e),
            }
        }
        // An undirected edge between two tables follows the one orientation
        // its edge table has.
        let mut steps = steps.clone();
        for step in &mut steps {
            if step.direction != Direction::Any {
                continue;
            }
            let e = bindings[&step.edge].edge.expect("resolved");
            let (left, right) = (
                vertex_table(&bindings[&step.left]),
                vertex_table(&bindings[&step.right]),
            );
            let forward = fits(graph, e, left, right, Direction::Right);
            let backward = fits(graph, e, left, right, Direction::Left);
            step.direction = match (forward, backward) {
                (true, false) => Direction::Right,
                (false, true) => Direction::Left,
                _ => Direction::Any,
            };
        }
        lowered.push(lower_one(
            pattern, graph, &bindings, &order, &steps, anonymous, schema_of, usage,
        )?);
    }
    if lowered.len() > 1 {
        let (shared, fills) = shared_properties(&order, &combinations, schema_of, usage)?;
        for (l, combination) in lowered.iter_mut().zip(&combinations) {
            l.shared = shared.clone();
            // A property of another of the variable's tables is NULL here.
            for (var, table) in order.iter().zip(combination) {
                let Some(nulls) = fills.get(var).and_then(|f| f.get(table.name())) else {
                    continue;
                };
                if let Some(source) = l.sources.iter_mut().find(|s| &s.var == var) {
                    source.nulls = nulls.clone();
                }
            }
        }
    }
    Ok(lowered)
}

/// Every combination of tables, one per variable of `order`, in which each
/// step's edge table connects its two nodes' tables; at most `limit + 1`.
fn combinations<'g>(
    graph: &PropertyGraph,
    order: &[String],
    steps: &[Step],
    candidates: &BTreeMap<String, Vec<Table<'g>>>,
    limit: usize,
) -> Vec<Vec<Table<'g>>> {
    let at = |var: &str| order.iter().position(|v| v == var).expect("a variable");
    // (left, edge, right, direction), and the variable after which all three
    // are chosen.
    let checks: Vec<(usize, usize, usize, Direction, usize)> = steps
        .iter()
        .map(|s| {
            let (l, e, r) = (at(&s.left), at(&s.edge), at(&s.right));
            (l, e, r, s.direction, l.max(e).max(r))
        })
        .collect();
    let choices: Vec<&Vec<Table>> = order.iter().map(|v| &candidates[v]).collect();
    let mut out = Vec::new();
    let mut chosen = Vec::new();
    #[allow(clippy::too_many_arguments)]
    fn walk<'g>(
        graph: &PropertyGraph,
        choices: &[&Vec<Table<'g>>],
        checks: &[(usize, usize, usize, Direction, usize)],
        limit: usize,
        chosen: &mut Vec<Table<'g>>,
        out: &mut Vec<Vec<Table<'g>>>,
    ) {
        let i = chosen.len();
        if i == choices.len() {
            out.push(chosen.clone());
            return;
        }
        for table in choices[i].iter() {
            if out.len() > limit {
                return;
            }
            chosen.push(*table);
            let ok = checks.iter().filter(|c| c.4 == i).all(|&(l, e, r, d, _)| {
                let e = chosen[e].edge().expect("an edge");
                fits(graph, e, chosen[l].vertex(), chosen[r].vertex(), d)
            });
            if ok {
                walk(graph, choices, checks, limit, chosen, out);
            }
            chosen.pop();
        }
    }
    walk(graph, &choices, &checks, limit, &mut chosen, &mut out);
    out
}

/// Why no combination of tables fits the pattern's edges.
fn no_combination(
    graph: &PropertyGraph,
    bindings: &BTreeMap<String, Binding>,
    steps: &[Step],
    candidates: &BTreeMap<String, Vec<Table>>,
) -> String {
    // Every variable has one table: the edge that does not connect its nodes.
    if candidates.values().all(|c| c.len() == 1) {
        let mut bindings = bindings.clone();
        for (var, tables) in candidates {
            let b = bindings.get_mut(var).expect("a variable");
            match tables[0] {
                Table::Vertex(source) => b.vertex = Some(source),
                Table::Edge(e) => b.edge = Some(e),
            }
        }
        for step in steps {
            let e = bindings[&step.edge].edge.expect("resolved");
            let left = vertex_table(&bindings[&step.left]);
            let right = vertex_table(&bindings[&step.right]);
            if !fits(graph, e, left, right, step.direction) {
                return contradiction(graph, e, step, &bindings);
            }
        }
    }
    let list = |var: &str| {
        names(candidates[var].iter().map(|t| t.name()))
            .replace(", ", " or ")
            .to_string()
    };
    // An edge that fits none of the tables its nodes can be.
    for step in steps {
        let fitting = candidates[&step.edge].iter().any(|e| {
            candidates[&step.left].iter().any(|l| {
                candidates[&step.right].iter().any(|r| {
                    fits(
                        graph,
                        e.edge().expect("an edge"),
                        l.vertex(),
                        r.vertex(),
                        step.direction,
                    )
                })
            })
        });
        if fitting {
            continue;
        }
        let arrow = match step.direction {
            Direction::Right => "->",
            Direction::Left => "<-",
            Direction::Any => "-",
        };
        let (left, right) = (
            written(&step.left, &bindings[&step.left]),
            written(&step.right, &bindings[&step.right]),
        );
        return format!(
            "no edge table of graph '{}' fits {} as written, {left}{arrow}{right}: the edge can be a row of {}, {left} of {} and {right} of {}, and none of those edge tables connects them that way, so the pattern can match nothing; check the labels and the direction",
            graph.name,
            describe_var(&step.edge, true),
            list(&step.edge),
            list(&step.left),
            list(&step.right),
        );
    }
    "no combination of the tables its variables can be fits every edge of the pattern, so it can match nothing; check the labels and the directions".to_string()
}

/// The properties a variable over several tables reads as NULL, per variable
/// and table: those some of its other tables have, typed as they read them.
type Fills = BTreeMap<String, BTreeMap<String, Vec<(String, DataType)>>>;

/// The properties of each named variable over several tables (#412). A
/// property one of its tables has reads as NULL in the rows of the tables
/// that lack it, typed as the tables that have it read it together: the
/// second result, per variable and table, the NULLs to add. The first is,
/// per variable, the properties every table has (see [`Lowered::shared`]).
/// Refuses a property the query reads that no table has, or that tables
/// have with types that do not mix.
fn shared_properties(
    order: &[String],
    combinations: &[Vec<Table>],
    schema_of: &dyn Fn(&TableReference) -> Result<SchemaRef>,
    usage: &Usage,
) -> Result<(BTreeMap<String, Vec<String>>, Fills)> {
    let mut shared = BTreeMap::new();
    let mut fills: Fills = BTreeMap::new();
    for (i, var) in order.iter().enumerate() {
        if var.starts_with("__ursa_") {
            continue;
        }
        let mut tables: Vec<Table> = Vec::new();
        for c in combinations {
            if !tables.iter().any(|t| t.name() == c[i].name()) {
                tables.push(c[i]);
            }
        }
        if tables.len() < 2 {
            continue;
        }
        // Each table's properties and their types, in its order.
        let mut typed: Vec<(&str, Vec<(String, DataType)>)> = Vec::new();
        for table in &tables {
            let (reference, columns) = match table {
                Table::Vertex(VertexSource::Table(v)) => (
                    &v.table,
                    properties(&v.table, &v.labels(), &[v.key.as_str()], schema_of)?,
                ),
                Table::Edge(e) => (
                    &e.table,
                    properties(
                        &e.table,
                        &e.labels(),
                        &[e.source.as_str(), e.destination.as_str()],
                        schema_of,
                    )?,
                ),
                Table::Vertex(VertexSource::Nodes) => continue,
            };
            let schema = schema_of(reference)?;
            let of = |column: &str| {
                schema
                    .field_with_name(column)
                    .map(|f| f.data_type().clone())
                    .ok()
            };
            let list: Vec<(String, DataType)> = match columns {
                None => schema
                    .fields()
                    .iter()
                    .map(|f| (f.name().clone(), f.data_type().clone()))
                    .collect(),
                Some(columns) => columns
                    .iter()
                    .filter_map(|(column, name)| Some((name.clone(), of(column)?)))
                    .collect(),
            };
            typed.push((table.name(), list));
        }
        let type_in = |table: &[(String, DataType)], name: &str| {
            table
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, t)| t.clone())
        };
        // A property's type in the tables that have it, read together:
        // `None` when no table has it; an error when the types do not mix.
        let common = |name: &str| -> std::result::Result<Option<DataType>, String> {
            // (the common type, the first table with it, its type there)
            let mut result: Option<(DataType, &str, DataType)> = None;
            for (table, list) in &typed {
                let Some(t) = type_in(list, name) else {
                    continue;
                };
                result = match result {
                    None => Some((t.clone(), table, t)),
                    Some((r, first, first_type)) => match common_type(&r, &t) {
                        Some(c) => Some((c, first, first_type)),
                        None => {
                            return Err(format!(
                                "property '{name}' is {first_type} in {first} but {t} in {table}, which do not mix"
                            ))
                        }
                    },
                };
            }
            Ok(result.map(|(t, ..)| t))
        };
        let in_every = |name: &str| typed.iter().all(|(_, l)| type_in(l, name).is_some());
        let visible: Vec<String> = typed[0]
            .1
            .iter()
            .map(|(n, _)| n.clone())
            .filter(|n| in_every(n) && common(n).is_ok())
            .collect();
        // Every property some table has, in the order the tables give them.
        let mut every: Vec<String> = Vec::new();
        for (_, list) in &typed {
            for (n, _) in list {
                if !every.contains(n) {
                    every.push(n.clone());
                }
            }
        }
        for name in &every {
            let Ok(Some(t)) = common(name) else {
                continue;
            };
            for (table, list) in &typed {
                if type_in(list, name).is_none() {
                    fills
                        .entry(var.clone())
                        .or_default()
                        .entry(table.to_string())
                        .or_default()
                        .push((name.clone(), t.clone()));
                }
            }
        }
        let what = describe_var(var, bindings_is_edge(&tables));
        let kind = match bindings_is_edge(&tables) {
            true => "edge",
            false => "vertex",
        };
        let tables_named = names(typed.iter().map(|(t, _)| *t)).replace(", ", " and ");
        if let Some(Some(read)) = usage.reads.get(var) {
            for property in read {
                match common(property) {
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        return pattern_err(format!(
                            "{what} can be a row of {kind} tables {tables_named}, and none of them has property '{property}'; their properties are {} (#412)",
                            names(every.iter().map(String::as_str))
                        ))
                    }
                    Err(why) => {
                        return pattern_err(format!(
                            "{what} can be a row of {kind} tables {tables_named}, and {why}; give '{var}' a label (#412)"
                        ))
                    }
                }
            }
        }
        shared.insert(var.clone(), visible);
    }
    Ok((shared, fills))
}

/// Whether the tables are edge tables.
fn bindings_is_edge(tables: &[Table]) -> bool {
    matches!(tables.first(), Some(Table::Edge(_)))
}

/// The type two columns of these types are read as together, under a
/// `UNION ALL` of a variable's tables: the same type, two numbers, or two
/// strings; `None` when they do not mix (#412).
pub fn common_type(
    a: &datafusion::arrow::datatypes::DataType,
    b: &datafusion::arrow::datatypes::DataType,
) -> Option<datafusion::arrow::datatypes::DataType> {
    use datafusion::logical_expr::type_coercion::binary::comparison_coercion;
    let string =
        |t: &DataType| matches!(t, DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View);
    if a == b {
        return Some(a.clone());
    }
    match (a, b) {
        (DataType::Null, other) | (other, DataType::Null) => Some(other.clone()),
        _ if (a.is_numeric() && b.is_numeric()) || (string(a) && string(b)) => {
            comparison_coercion(a, b)
        }
        _ => None,
    }
}

/// [`lower`] for one combination of tables: every variable of `bindings`
/// has its table.
#[allow(clippy::too_many_arguments)]
fn lower_one(
    pattern: &Pattern,
    graph: &PropertyGraph,
    bindings: &BTreeMap<String, Binding>,
    order: &[String],
    steps: &[Step],
    mut anonymous: usize,
    schema_of: &dyn Fn(&TableReference) -> Result<SchemaRef>,
    usage: &Usage,
) -> Result<Lowered> {
    let order = order.to_vec();
    let steps = steps.to_vec();

    // The edges searched on the index: quantified edges, and the edge of a
    // path with a variable, a selector or a mode.
    let mut searched: Vec<(usize, Option<String>, Selector, Mode)> = Vec::new(); // (step, path var, …)
    for (i, path) in pattern.paths.iter().enumerate() {
        let edges: Vec<usize> = (0..steps.len()).filter(|&s| steps[s].path == i).collect();
        let whole = path.var.is_some() || path.selector != Selector::All || path.mode != Mode::Walk;
        if let Some(var) = &path.var {
            if bindings.contains_key(var)
                || pattern.paths[..i]
                    .iter()
                    .any(|p| p.var.as_ref() == Some(var))
            {
                return pattern_err(format!(
                    "'{var}' names a path and another variable; give the path its own name"
                ));
            }
        }
        if whole && edges.len() > 1 {
            return pattern_err(
                "a path mode (TRAIL, SIMPLE or ACYCLIC) with a selector over a path of several edges is not supported yet: write the mode without ANY or ALL SHORTEST, as p = TRAIL (a)-[e]->*(b)-[f]->(c), or the selector without the mode. Both go together on a path that is one edge between two nodes",
            );
        }
        if whole && edges.is_empty() {
            if path.var.is_some() {
                return pattern_err(
                    "a path variable needs a path with an edge, as p = (a)-[e]->*(b)",
                );
            }
            continue;
        }
        for s in edges {
            if whole {
                searched.push((s, path.var.clone(), path.selector, path.mode));
            } else if steps[s].quantifier.is_some() {
                searched.push((s, None, Selector::All, Mode::Walk));
            }
        }
    }
    for (s, _, selector, mode) in &searched {
        let step = &steps[*s];
        let quantifier = step.quantifier.unwrap_or(Quantifier::ONCE);
        let b = &bindings[&step.edge];
        let e = b.edge.expect("resolved");
        let edge = describe_var(&step.edge, true);
        if *selector == Selector::All && *mode == Mode::Walk && quantifier.max.is_none() {
            return pattern_err(format!(
                "{edge} has no upper bound, so its walks are endless; give it one, as {{1,3}}, keep the shortest with ANY SHORTEST, or use TRAIL, SIMPLE or ACYCLIC"
            ));
        }
        let ends = (
            graph.endpoint_vertex(e, true).map(|v| v.name.as_str()),
            graph.endpoint_vertex(e, false).map(|v| v.name.as_str()),
        );
        if ends.0 != ends.1
            && (quantifier.min != 1
                || quantifier.max != Some(1)
                || step.direction == Direction::Any)
        {
            return pattern_err(format!(
                "{edge} joins two vertex tables ({} and {}), so it cannot repeat, be undirected or match no edge; only a quantified edge within one vertex table can",
                ends.0.unwrap_or("?"),
                ends.1.unwrap_or("?")
            ));
        }
    }
    let is_searched = |i: usize| searched.iter().any(|(s, ..)| *s == i);

    // Each node variable's columns, and its key's property names.
    let mut node_columns: BTreeMap<&str, (TableReference, Columns)> = BTreeMap::new();
    for var in &order {
        let b = &bindings[var];
        if b.is_edge {
            continue;
        }
        let read = match b.vertex.as_ref().expect("resolved") {
            VertexSource::Table(v) => (
                v.table.clone(),
                properties(&v.table, &v.labels(), &[v.key.as_str()], schema_of)?,
            ),
            VertexSource::Nodes => (
                TableReference::partial(graph.name.as_str(), super::schema::NODES),
                None,
            ),
        };
        node_columns.insert(var.as_str(), read);
    }
    let key = |var: &str| -> VarColumn {
        match bindings[var].vertex.as_ref().expect("resolved") {
            VertexSource::Table(v) => (var.to_string(), v.key.clone()),
            VertexSource::Nodes => (var.to_string(), super::schema::ID.to_string()),
        }
    };
    let key_names = |var: &str| -> Vec<String> {
        let (_, column) = key(var);
        match &node_columns[var].1 {
            None => vec![column],
            Some(columns) => columns
                .iter()
                .filter(|(c, _)| *c == column)
                .map(|(_, n)| n.clone())
                .collect(),
        }
    };
    // Bound: a condition on the node alone names the values of its key.
    let is_bound = |var: &str| {
        usage
            .bound
            .get(var)
            .is_some_and(|ps| key_names(var).iter().any(|n| ps.contains(n)))
    };
    let reads_only_its_key = |var: &str| match usage.reads.get(var) {
        _ if !usage.enabled => false,
        None => true,
        Some(None) => false,
        Some(Some(ps)) => {
            let names = key_names(var);
            ps.iter().all(|p| names.contains(p))
        }
    };
    // Whether the index of `e` has the keys of `var`'s table as its nodes.
    let known = |e: &EdgeTable, var: &str| match bindings[var].vertex.as_ref().expect("resolved") {
        VertexSource::Table(v) => {
            graph
                .endpoint_vertex(e, true)
                .is_some_and(|t| t.name == v.name)
                && graph
                    .endpoint_vertex(e, false)
                    .is_some_and(|t| t.name == v.name)
        }
        VertexSource::Nodes => graph.vertex_tables.is_empty() && graph.edge_tables.len() == 1,
    };
    // Whether the index of `e` keeps every edge a join of `e` to `var`'s
    // table keeps: it drops edges to values that are no key of its ends'
    // tables, so `var` must read one of them.
    let in_index = |e: &EdgeTable, var: &str| match (
        graph.endpoint_vertex(e, true),
        graph.endpoint_vertex(e, false),
    ) {
        (Some(s), Some(d)) => {
            vertex_table(&bindings[var]).is_some_and(|v| v.name == s.name || v.name == d.name)
        }
        _ => true,
    };
    let expandable = |i: usize| {
        let step = &steps[i];
        let b = &bindings[&step.edge];
        let e = b.edge.expect("resolved");
        !is_searched(i)
            && b.conditions.is_empty()
            && !usage.reads.contains_key(&step.edge)
            && usage.indexed.contains(&e.table)
            && in_index(e, &step.left)
            && in_index(e, &step.right)
    };

    // From each bound node, the fixed edges of its path, outward, each from
    // the keys the one before reached; and the searched edges on the way,
    // from those keys too (see the module docs). (step, reversed, starts)
    let mut planned: Vec<(usize, bool, Starts)> = Vec::new();
    // Per node, where its keys come from, and the segment count when it
    // was reached.
    let mut reached: BTreeMap<String, (Starts, usize)> = BTreeMap::new();
    for var in &order {
        if !bindings[var].is_edge && is_bound(var) {
            reached.insert(var.clone(), (Starts::Node, 0));
        }
    }
    let mut done = vec![false; pattern.paths.len()];
    loop {
        let mut progress = false;
        for (i, finished) in done.iter_mut().enumerate() {
            if *finished {
                continue;
            }
            let path_steps: Vec<usize> = (0..steps.len()).filter(|&s| steps[s].path == i).collect();
            let Some(&first) = path_steps.first() else {
                *finished = true;
                continue;
            };
            let mut nodes = vec![steps[first].left.clone()];
            nodes.extend(path_steps.iter().map(|&s| steps[s].right.clone()));
            let Some(root) = nodes.iter().position(|n| reached.contains_key(n)) else {
                continue;
            };
            *finished = true;
            progress = true;
            for (j, &s) in path_steps.iter().enumerate().skip(root) {
                let Some(&(from, _)) = reached.get(&nodes[j]) else {
                    break;
                };
                if !is_searched(s) && !expandable(s) {
                    break;
                }
                planned.push((s, false, from));
                let segment = planned.len() - 1;
                reached
                    .entry(nodes[j + 1].clone())
                    .or_insert((Starts::After { segment, end: true }, planned.len()));
            }
            for j in (0..root).rev() {
                let s = path_steps[j];
                let Some(&(from, _)) = reached.get(&nodes[j + 1]) else {
                    break;
                };
                // A search runs from its first node: it cannot be reversed.
                if is_searched(s) || !expandable(s) {
                    break;
                }
                planned.push((s, true, from));
                let segment = planned.len() - 1;
                reached
                    .entry(nodes[j].clone())
                    .or_insert((Starts::After { segment, end: true }, planned.len()));
            }
        }
        if !progress {
            break;
        }
    }
    // The searched edges no bound node reached run from their first node.
    for (s, ..) in &searched {
        if !planned.iter().any(|(p, ..)| p == s) {
            planned.push((*s, false, Starts::Node));
        }
    }
    // Or the pattern is a triangle that no node is bound in.
    let triangle = triangle_of(&order, &steps, bindings, usage)
        .filter(|(e, nodes, _)| planned.is_empty() && nodes.iter().all(|n| known(e, n)))
        .map(|(e, nodes, steps)| Triangle {
            var: "__ursa_triangle".to_string(),
            edges: e.table.clone(),
            source: e.source.clone(),
            destination: e.destination.clone(),
            nodes: nodes.map(|n| (n.to_string(), key(n))),
            steps,
        });
    let is_expanded = |i: usize| triangle.is_some() || planned.iter().any(|(s, ..)| *s == i);

    let reverse = |d: Direction| match d {
        Direction::Right => Direction::Left,
        Direction::Left => Direction::Right,
        Direction::Any => Direction::Any,
    };
    let mut segments: Vec<Segment> = Vec::new();
    for &(s, reversed, starts) in &planned {
        let step = &steps[s];
        let e = bindings[&step.edge].edge.expect("resolved");
        let (start, end) = match reversed {
            false => (step.left.clone(), step.right.clone()),
            true => (step.right.clone(), step.left.clone()),
        };
        let search = searched.iter().find(|(x, ..)| *x == s);
        let (path, selector, mode) = match search {
            Some((_, path, selector, mode)) => (path.clone(), *selector, *mode),
            None => (None, Selector::All, Mode::Walk),
        };
        let var = match &path {
            Some(p) => p.clone(),
            None => {
                anonymous += 1;
                format!("__ursa_{anonymous}")
            }
        };
        // The keys the last node can have, when they are known by now.
        let targets = match reached.get(&end) {
            _ if is_bound(&end) => Some(Starts::Node),
            Some(&(after @ Starts::After { .. }, when)) if when <= segments.len() => Some(after),
            _ => None,
        };
        // An edge with a condition that is not searched is joined.
        let needed = [e.source.as_str(), e.destination.as_str()];
        let edge_properties = properties(&e.table, &e.labels(), &needed, schema_of)?;
        let cost = bindings[&step.edge].cost.clone();
        let condition = match (bindings[&step.edge].conditions.as_slice(), &cost) {
            ([sql], _) => Some(EdgeCondition {
                sql: sql.clone(),
                columns: edge_properties.clone(),
                cost: cost.clone(),
            }),
            ([], Some(_)) => Some(EdgeCondition {
                sql: "TRUE".to_string(),
                columns: edge_properties.clone(),
                cost: cost.clone(),
            }),
            _ => None,
        };
        // A cost and the cheapest path go together, on an edge that repeats
        // without a bound.
        let shown_edge = match step.edge.starts_with("__ursa_") {
            true => "e",
            false => step.edge.as_str(),
        };
        match (selector == Selector::Cheapest, &cost) {
            (true, None) => {
                return pattern_err(format!(
                    "ANY CHEAPEST needs what an edge costs: write it in the edge, as -[{shown_edge} COST {shown_edge}.weight]->*"
                ))
            }
            (false, Some(_)) => {
                return pattern_err(format!(
                    "the COST in edge '{shown_edge}' is for the cheapest path: write ANY CHEAPEST before the path, as ANY CHEAPEST (a)-[{shown_edge} COST {shown_edge}.weight]->*(b)"
                ))
            }
            (true, Some(_)) => {
                let repeats = step.quantifier.is_some_and(|q| q.min <= 1 || q.max.is_some());
                if !repeats {
                    return pattern_err(format!(
                        "ANY CHEAPEST takes an edge that repeats, as -[{shown_edge} COST {shown_edge}.weight]->*, ->+ or up to a number of edges, as ->{{1,5}}; at least {} edges needs an upper bound too, as ->{{{0},10}}",
                        step.quantifier.map_or(1, |q| q.min)
                    ));
                }
                if mode != Mode::Walk {
                    return pattern_err(
                        "ANY CHEAPEST does not take a path mode yet: with * or + a cheapest path repeats nothing anyway, as every cost is above 0",
                    );
                }
            }
            (false, None) => {}
        }
        segments.push(Segment {
            var,
            path,
            edge: step.edge.clone(),
            edges: e.table.clone(),
            source: e.source.clone(),
            destination: e.destination.clone(),
            known_only: known(e, &start),
            start_key: key(&start),
            start,
            end_key: key(&end),
            end,
            direction: if reversed {
                reverse(step.direction)
            } else {
                step.direction
            },
            quantifier: step.quantifier.unwrap_or(Quantifier::ONCE),
            selector,
            mode,
            fixed: search.is_none(),
            starts,
            targets,
            condition,
            properties: edge_properties,
        });
    }

    // Nodes the query reads only the key of, at the end of a segment whose
    // index's nodes are their table's keys: their key is that segment's column.
    let mut aliases: Vec<Alias> = Vec::new();
    for var in &order {
        if bindings[var].is_edge || !reads_only_its_key(var) {
            continue;
        }
        let at = segments
            .iter()
            .zip(&planned)
            .find_map(|(segment, &(s, ..))| {
                let e = bindings[&steps[s].edge].edge.expect("resolved");
                if !known(e, var) {
                    return None;
                }
                let column = if &segment.start == var {
                    super::path_search::START
                } else if &segment.end == var {
                    super::path_search::END
                } else {
                    return None;
                };
                Some((segment.var.clone(), column.to_string()))
            });
        let corner = || {
            let t = triangle.as_ref()?;
            let i = t.nodes.iter().position(|(n, _)| n == var)?;
            Some((t.var.clone(), super::triangles::NODES[i].to_string()))
        };
        if let Some(column) = at.or_else(corner) {
            aliases.push(Alias {
                var: var.clone(),
                column,
            });
        }
    }
    // Where a node's key is read: its table's key column, or a segment's.
    let at = |var: &str| -> VarColumn {
        match aliases.iter().find(|a| a.var == var) {
            Some(a) => a.column.clone(),
            None => key(var),
        }
    };

    let undirected: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter(|(i, s)| s.direction == Direction::Any && !is_expanded(*i))
        .map(|(i, _)| i)
        .collect();
    if undirected.len() > MAX_UNDIRECTED {
        return pattern_err(format!(
            "a pattern may have at most {MAX_UNDIRECTED} undirected edges (-[e]-); give some a direction"
        ));
    }
    let mut sources = Vec::new();
    for var in &order {
        let b = &bindings[var];
        if b.is_edge
            && steps
                .iter()
                .zip(0..)
                .any(|(s, i)| &s.edge == var && is_expanded(i))
        {
            continue;
        }
        let (table, columns) = if b.is_edge {
            let e = b.edge.expect("resolved");
            let needed = [e.source.as_str(), e.destination.as_str()];
            (
                e.table.clone(),
                properties(&e.table, &e.labels(), &needed, schema_of)?,
            )
        } else {
            node_columns[var.as_str()].clone()
        };
        sources.push(Source {
            var: var.clone(),
            table,
            columns,
            joined: !aliases.iter().any(|a| &a.var == var),
            vertex: match b.is_edge {
                true => None,
                false => vertex_table(b).map(|v| (v.name.clone(), v.key.clone())),
            },
            nulls: Vec::new(),
        });
    }

    let mut branches = Vec::new();
    for mask in 0..(1usize << undirected.len()) {
        let mut joins = Vec::new();
        for segment in &segments {
            let column = |name: &str| (segment.var.clone(), name.to_string());
            for (name, var) in [
                (super::path_search::START, &segment.start),
                (super::path_search::END, &segment.end),
            ] {
                let (a, b) = (column(name), at(var));
                if a != b {
                    joins.push(Join::Equal(a, b));
                }
            }
        }
        for (i, (node, _)) in triangle.iter().flat_map(|t| t.nodes.iter().enumerate()) {
            let name = super::triangles::NODES[i].to_string();
            let (a, b) = (("__ursa_triangle".to_string(), name), at(node));
            if a != b {
                joins.push(Join::Equal(a, b));
            }
        }
        for (i, step) in steps.iter().enumerate() {
            if is_expanded(i) {
                continue;
            }
            let e = bindings[&step.edge].edge.expect("resolved");
            let src = (step.edge.clone(), e.source.clone());
            let dst = (step.edge.clone(), e.destination.clone());
            let reversed = match step.direction {
                Direction::Right => false,
                Direction::Left => true,
                Direction::Any => {
                    let bit = undirected.iter().position(|&u| u == i).unwrap();
                    let reversed = mask & (1 << bit) != 0;
                    if reversed {
                        // A self-loop matches once, in the forward branch.
                        joins.push(Join::NotEqual(src.clone(), dst.clone()));
                    }
                    reversed
                }
            };
            let (from, to) = if reversed {
                (&step.right, &step.left)
            } else {
                (&step.left, &step.right)
            };
            joins.push(Join::Equal(src, at(from)));
            joins.push(Join::Equal(dst, at(to)));
        }
        branches.push(joins);
    }
    // A searched edge's condition is the search's ([`Segment::condition`]).
    let of_a_search =
        |var: &String| (0..steps.len()).any(|i| is_searched(i) && &steps[i].edge == var);
    let mut conditions: Vec<String> = order
        .iter()
        .filter(|var| !of_a_search(var))
        .flat_map(|var| bindings[var].conditions.iter().cloned())
        .collect();
    conditions.extend(pattern.condition.clone());
    let union = steps
        .iter()
        .enumerate()
        .any(|(i, s)| s.direction == Direction::Any && !is_searched(i));
    // What the result says about its columns (`provenance`): the named
    // variables, and the pattern's edges.
    let named = |var: &str| {
        // A union's node says the node it stands for.
        if let Some(rest) = var.strip_prefix(UNION_END) {
            let written = rest.split_once('_').map(|(_, written)| written)?;
            return (!written.starts_with("__ursa_")).then(|| written.to_string());
        }
        (!var.starts_with("__ursa_") || var.starts_with(PATH_ELEMENT)).then(|| var.to_string())
    };
    let mut variables: Vec<Variable> = order
        .iter()
        .filter(|var| named(var).is_some())
        .map(|var| {
            let b = &bindings[var];
            let kind = match b.is_edge {
                true => VariableKind::Edge {
                    label: b.edge.expect("resolved").name.clone(),
                },
                false => VariableKind::Node {
                    label: vertex_table(b).map(|v| v.name.clone()),
                    keys: key_names(var),
                },
            };
            Variable {
                var: var.clone(),
                kind,
            }
        })
        .collect();
    for step in &steps {
        let Some(path) = &pattern.paths[step.path].var else {
            continue;
        };
        if variables.iter().any(|v| &v.var == path) {
            continue;
        }
        variables.push(Variable {
            var: path.clone(),
            kind: VariableKind::Path {
                edges: bindings[&step.edge].edge.expect("resolved").name.clone(),
                vertices: vertex_table(&bindings[&step.left]).map(|v| v.name.clone()),
            },
        });
    }
    let edges = steps
        .iter()
        .map(|step| {
            // As written: the same in every combination of tables (#412).
            let (from, to) = match step.written {
                Direction::Left => (&step.right, &step.left),
                Direction::Right | Direction::Any => (&step.left, &step.right),
            };
            PatternEdge {
                from: named(from),
                to: named(to),
                directed: step.written != Direction::Any,
                edge: named(&step.edge),
                label: bindings[&step.edge].edge.expect("resolved").name.clone(),
                quantifier: step.quantifier.map(|q| (q.min, q.max)),
                // A path the planner named (`__ursa_…`) is unnamed here.
                path: pattern.paths[step.path].var.as_deref().and_then(named),
            }
        })
        .collect();
    Ok(Lowered {
        sources,
        segments,
        triangle,
        aliases,
        branches,
        union,
        conditions,
        columns: pattern.columns.clone(),
        variables,
        edges,
        shared: BTreeMap::new(),
    })
}

/// The edge table, the nodes and the steps between them (each to the next,
/// the last to the first) of a pattern that is a triangle: three edges of one
/// table, none of whose columns are read, one between each two of three
/// nodes. `order` is the pattern's variables.
#[allow(clippy::type_complexity)]
fn triangle_of<'g, 's>(
    order: &[String],
    steps: &'s [Step],
    bindings: &BTreeMap<String, Binding<'g>>,
    usage: &Usage,
) -> Option<(&'g EdgeTable, [&'s str; 3], [super::triangles::Step; 3])> {
    use super::triangles::Step as Way;
    let [first, _, _] = steps else {
        return None;
    };
    // Three nodes and three edges, so no edge variable is written twice and
    // no node is on its own.
    if !usage.triangles || order.len() != 6 {
        return None;
    }
    let e = bindings[&first.edge].edge?;
    let plain = |s: &Step| {
        let b = &bindings[&s.edge];
        s.quantifier.is_none()
            && b.conditions.is_empty()
            && !usage.reads.contains_key(&s.edge)
            && b.edge.is_some_and(|x| x.name == e.name)
    };
    if !steps.iter().all(plain) {
        return None;
    }
    let (a, b) = (first.left.as_str(), first.right.as_str());
    if a == b {
        return None;
    }
    let c = steps
        .iter()
        .flat_map(|s| [s.left.as_str(), s.right.as_str()])
        .find(|n| *n != a && *n != b)?;
    let between = |from: &str, to: &str| {
        steps.iter().find_map(|s| {
            let forward = s.left == from && s.right == to;
            if !forward && !(s.left == to && s.right == from) {
                return None;
            }
            Some(match s.direction {
                Direction::Any => Way::Both,
                Direction::Right if forward => Way::Out,
                Direction::Left if !forward => Way::Out,
                _ => Way::In,
            })
        })
    };
    // Three edges, and one found for each of three different pairs.
    let ways = [between(a, b)?, between(b, c)?, between(c, a)?];
    Some((e, [a, b, c], ways))
}

/// The vertex table a variable is bound to, if it is bound to one.
fn vertex_table<'g>(b: &Binding<'g>) -> Option<&'g VertexTable> {
    match b.vertex {
        Some(VertexSource::Table(v)) => Some(v),
        _ => None,
    }
}

/// Whether edge table `e` can join `left` to `right` in `direction`, as far
/// as the vertex tables already known say.
fn fits(
    graph: &PropertyGraph,
    e: &EdgeTable,
    left: Option<&VertexTable>,
    right: Option<&VertexTable>,
    direction: Direction,
) -> bool {
    let from = graph.endpoint_vertex(e, true).map(|v| v.name.as_str());
    let to = graph.endpoint_vertex(e, false).map(|v| v.name.as_str());
    let matches = |side: Option<&VertexTable>, end: Option<&str>| match (side, end) {
        (Some(side), Some(end)) => side.name == end,
        _ => true,
    };
    let forward = matches(left, from) && matches(right, to);
    let backward = matches(left, to) && matches(right, from);
    match direction {
        Direction::Right => forward,
        Direction::Left => backward,
        Direction::Any => forward || backward,
    }
}

/// The refusal of `step`, whose edge table `e` does not connect the vertex
/// tables its nodes are bound to.
/// A node as written: `(a:person)`, `(:person|school)`, `(a)` or `()`.
fn written(var: &str, b: &Binding) -> String {
    let label = b.labels.join("|");
    match (var.starts_with("__ursa_"), label.is_empty()) {
        (true, false) => format!("(:{label})"),
        (true, true) => "()".to_string(),
        (false, false) => format!("({var}:{label})"),
        (false, true) => format!("({var})"),
    }
}

fn contradiction(
    graph: &PropertyGraph,
    e: &EdgeTable,
    step: &Step,
    bindings: &BTreeMap<String, Binding>,
) -> String {
    let end = |source: bool| graph.endpoint_vertex(e, source).map(|v| v.name.as_str());
    let (from, to) = (end(true).unwrap_or("?"), end(false).unwrap_or("?"));
    // A node as written, and the vertex table it is bound to.
    let node = |var: &str| {
        let b = &bindings[var];
        let table = vertex_table(b).map(|v| v.name.as_str()).unwrap_or("?");
        (written(var, b), table)
    };
    let (left, left_table) = node(&step.left);
    let (right, right_table) = node(&step.right);
    let (arrow, written, either) = match step.direction {
        Direction::Right => ("->", format!("from '{left_table}' to '{right_table}'"), ""),
        Direction::Left => ("<-", format!("from '{right_table}' to '{left_table}'"), ""),
        Direction::Any => (
            "-",
            format!("between '{left_table}' and '{right_table}'"),
            " in either direction",
        ),
    };
    format!(
        "edge table '{}' of graph '{}' goes from vertex table '{from}' to '{to}', but {} is written {left}{arrow}{right}, {written}; no edge of '{}' connects them{either}, so the pattern can match nothing",
        e.name,
        graph.name,
        describe_var(&step.edge, true),
        e.name,
    )
}

/// The columns an element table exposes, as (column, property name): `None`
/// when every label exposes every column under its own name; else its
/// labels' properties, plus the `needed` key or endpoint columns.
pub(super) fn properties(
    table: &TableReference,
    labels: &[Label],
    needed: &[&str],
    schema_of: &dyn Fn(&TableReference) -> Result<SchemaRef>,
) -> Result<Option<Vec<(String, String)>>> {
    let all = labels
        .iter()
        .all(|l| matches!(&l.properties, Properties::AllColumns { except } if except.is_empty()));
    if all {
        return Ok(None);
    }
    let schema = schema_of(table)?;
    let mut items: Vec<(String, String)> = Vec::new(); // (column, property)
    for label in labels {
        let columns: Vec<(String, String)> = match &label.properties {
            Properties::AllColumns { except } => schema
                .fields()
                .iter()
                .map(|f| f.name().clone())
                .filter(|c| !except.contains(c) && !super::composite::is_derived(c))
                .map(|c| (c.clone(), c))
                .collect(),
            Properties::Columns(columns) => columns.clone(),
            Properties::None => Vec::new(),
        };
        for item in columns {
            if !items.iter().any(|(_, name)| name == &item.1) {
                items.push(item);
            }
        }
    }
    for column in needed {
        if !items.iter().any(|(_, name)| name == column) {
            items.push((column.to_string(), column.to_string()));
        }
    }
    Ok(Some(items))
}

fn names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    if names.is_empty() {
        "none".to_string()
    } else {
        names.join(", ")
    }
}

/// A variable as a message names it.
fn shown(var: &str) -> String {
    if var.starts_with("__ursa_") {
        "an unnamed element".to_string()
    } else {
        var.to_string()
    }
}

fn describe_var(var: &str, edge: bool) -> String {
    match (var.starts_with("__ursa_"), edge) {
        (true, true) => "an unnamed edge".to_string(),
        (true, false) => "an unnamed node".to_string(),
        (false, true) => format!("edge '{var}'"),
        (false, false) => format!("node '{var}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(var: Option<&str>, label: Option<&str>, condition: Option<&str>) -> Spec {
        Spec {
            var: var.map(str::to_string),
            labels: label.map(|l| vec![l.to_string()]).unwrap_or_default(),
            condition: condition.map(str::to_string),
            cost: None,
        }
    }

    fn edges(path: &PathPattern) -> Vec<(Direction, Option<Quantifier>)> {
        path.elements
            .iter()
            .filter_map(|e| match e {
                Element::Edge(_, d, q) => Some((*d, *q)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn parses_a_pattern() {
        let p = parse(
            "social MATCH (a:Person WHERE a.age > (1 + 2))-[k:knows WHERE k.since > 2000]->(b IS Person),
             (b)<-[w]-(c), (c)-(d)-[x]-(e)->(f)<-(g)
             WHERE a.name <> b.name COLUMNS (a.name AS a, concat(b.name, ')') AS b)",
        )
        .unwrap();
        assert_eq!(p.graph, "social");
        assert_eq!(p.condition.as_deref(), Some("a.name <> b.name"));
        assert_eq!(p.columns, "a.name AS a, concat(b.name, ')') AS b");
        assert_eq!(
            p.paths[0].elements,
            vec![
                Element::Node(spec(Some("a"), Some("person"), Some("a.age > (1 + 2)"))),
                Element::Edge(
                    spec(Some("k"), Some("knows"), Some("k.since > 2000")),
                    Direction::Right,
                    None
                ),
                Element::Node(spec(Some("b"), Some("person"), None)),
            ]
        );
        assert_eq!(
            p.paths[1].elements,
            vec![
                Element::Node(spec(Some("b"), None, None)),
                Element::Edge(spec(Some("w"), None, None), Direction::Left, None),
                Element::Node(spec(Some("c"), None, None)),
            ]
        );
        let directions: Vec<Direction> = edges(&p.paths[2]).into_iter().map(|e| e.0).collect();
        assert_eq!(
            directions,
            vec![
                Direction::Any,
                Direction::Any,
                Direction::Right,
                Direction::Left
            ]
        );
        assert_eq!(p.paths[0].selector, Selector::All);
        assert_eq!(p.paths[0].mode, Mode::Walk);
    }

    #[test]
    fn parses_quantifiers_selectors_and_modes() {
        let q = |min, max| Some(Quantifier { min, max });
        for (path, expected) in [
            ("(a)-[e]->*(b)", (Direction::Right, q(0, None))),
            ("(a)-[e]-> *(b)", (Direction::Right, q(0, None))),
            ("(a)-[e]- > *(b)", (Direction::Right, q(0, None))),
            ("(a)-[e]->+(b)", (Direction::Right, q(1, None))),
            ("(a)<-[e]-?(b)", (Direction::Left, q(0, Some(1)))),
            ("(a)-[e]-*(b)", (Direction::Any, q(0, None))),
            ("(a)->{2}(b)", (Direction::Right, q(2, Some(2)))),
            ("(a)-[e]->{1,3}(b)", (Direction::Right, q(1, Some(3)))),
            ("(a)-[e]->{2,}(b)", (Direction::Right, q(2, None))),
            ("(a)-[e]->{,3}(b)", (Direction::Right, q(0, Some(3)))),
            ("(a)-[e]->{,}(b)", (Direction::Right, q(0, None))),
            ("(a)-[e]->(b)", (Direction::Right, None)),
        ] {
            let p = parse(&format!("g MATCH {path} COLUMNS (a.id)")).unwrap();
            assert_eq!(edges(&p.paths[0]), vec![expected], "{path}");
        }
        for (path, var, selector, mode) in [
            (
                "p = ANY SHORTEST (a)-[e]->*(b)",
                Some("p"),
                Selector::Shortest(1),
                Mode::Walk,
            ),
            ("ANY (a)-[e]->*(b)", None, Selector::Shortest(1), Mode::Walk),
            (
                "ANY 2 TRAIL (a)-[e]->*(b)",
                None,
                Selector::Shortest(2),
                Mode::Trail,
            ),
            (
                "q = SHORTEST 3 PATHS (a)-[e]->*(b)",
                Some("q"),
                Selector::Shortest(3),
                Mode::Walk,
            ),
            (
                "ALL SHORTEST ACYCLIC PATH (a)-[e]->*(b)",
                None,
                Selector::AllShortest,
                Mode::Acyclic,
            ),
            (
                "ALL SIMPLE (a)-[e]->{1,2}(b)",
                None,
                Selector::All,
                Mode::Simple,
            ),
            (
                "p = WALK (a)-[e]->{1,2}(b)",
                Some("p"),
                Selector::All,
                Mode::Walk,
            ),
        ] {
            let p = parse(&format!("g MATCH {path} COLUMNS (a.id)")).unwrap();
            let path0 = &p.paths[0];
            assert_eq!(
                (path0.var.as_deref(), path0.selector, path0.mode),
                (var, selector, mode),
                "{path}"
            );
        }
    }

    #[test]
    fn refuses_what_is_not_supported_yet_and_reports_errors() {
        for (body, expected) in [
            (
                "g MATCH ANY SHORTEST 5 (a)-[e]->*(b) COLUMNS (a.id)",
                "for several, write SHORTEST k",
            ),
            (
                "g MATCH SHORTEST (a)-[e]->*(b) COLUMNS (a.id)",
                "SHORTEST takes a number",
            ),
            ("g MATCH SHORTEST 0 (a)-[e]->*(b) COLUMNS (a.id)", "above 0"),
            (
                "g MATCH (a)-[e]->{3,1}(b) COLUMNS (a.id)",
                "lower bound 3 is above its upper bound 1",
            ),
            (
                "g MATCH (a)-[e]->{x}(b) COLUMNS (a.id)",
                "expected a number or ','",
            ),
            (
                "g MATCH ((a)-[e]->(b))* COLUMNS (a.id)",
                "parenthesized path patterns",
            ),
            ("g MATCH (a:x&y) COLUMNS (a.id)", "label expressions"),
            ("g MATCH (a:!x) COLUMNS (a.id)", "label expressions"),
            ("g MATCH (a IS x|(y)) COLUMNS (a.id)", "label expressions"),
            (
                "g MATCH ()-[]->()",
                "a GRAPH_TABLE without COLUMNS returns the properties of the pattern's named nodes and edges",
            ),
            (
                "g MATCH ()-[]->() COLUMNS (*)",
                "COLUMNS (*) returns the properties of the pattern's named nodes and edges, and it names none",
            ),
            (
                "g (a) COLUMNS (a.id)",
                "expected MATCH after the graph's name, found '('",
            ),
            (
                "g MATCH (a)-[e]=>(b) COLUMNS (a.id)",
                "expected '->' or '-' after ']'",
            ),
            (
                "g MATCH (a b c) COLUMNS (a.id)",
                "expected a variable, ':label', WHERE or ')'",
            ),
            ("g MATCH (a) COLUMNS (a.id) extra", "unexpected 'extra'"),
            ("g MATCH (a) COLUMNS ()", "COLUMNS (…) lists nothing"),
        ] {
            let message = parse(body).unwrap_err().to_string();
            assert!(message.contains(expected), "{body}\n{message}");
        }
    }

    #[test]
    fn columns_left_out_or_star_are_every_named_element() {
        for body in [
            "g MATCH (a:x)-[k:y]->(b), (b)-[]->(\"C\")",
            "g MATCH (a:x)-[k:y]->(b), (b)-[]->(\"C\") COLUMNS (*)",
            "g MATCH (a:x)-[k:y]->(b), (b)-[]->(\"C\") COLUMNS ( * )",
        ] {
            assert_eq!(
                parse(body).unwrap().columns,
                r#""a".*, "k".*, "b".*, "C".*"#,
                "{body}"
            );
        }
        // An edge that stands for several edges has no properties to return.
        assert_eq!(
            parse("g MATCH (a)-[k]->{1,2}(b), p = (b)-[f]->(c)")
                .unwrap()
                .columns,
            r#""a".*, "b".*, "c".*"#
        );
        // Other uses of * are left to the planner.
        assert_eq!(
            parse("g MATCH (a) COLUMNS (*, a.id)").unwrap().columns,
            "*, a.id"
        );
    }

    #[test]
    fn either_direction_edges_and_tilde_edges() {
        for path in ["(a)<-[e]->(b)", "(a)<-[e]- >(b)", "(a)<->(b)", "(a)<- >(b)"] {
            let p = parse(&format!("g MATCH {path} COLUMNS (a.id)")).unwrap();
            assert_eq!(edges(&p.paths[0]), vec![(Direction::Any, None)], "{path}");
        }
        let p = parse("g MATCH (a)<-[e]->{1,3}(b) COLUMNS (a.id)").unwrap();
        assert_eq!(
            edges(&p.paths[0]),
            vec![(
                Direction::Any,
                Some(Quantifier {
                    min: 1,
                    max: Some(3)
                })
            )]
        );
        for path in [
            "(a)~[e]~(b)",
            "(a)<~[e]~(b)",
            "(a)~[e]~>(b)",
            "(a)~(b)",
            "(a)<~(b)",
            "(a)-[e]~(b)",
            "(a)<-[e]~(b)",
        ] {
            let message = parse(&format!("g MATCH {path} COLUMNS (a.id)"))
                .unwrap_err()
                .to_string();
            assert!(
                message.contains("Ursa's edges are directed; use -[e]- to follow them either way"),
                "{path}\n{message}"
            );
        }
    }

    #[test]
    fn keep_and_one_row_per_match() {
        let path = |body: &str| {
            let p = parse(body).unwrap();
            (p.paths[0].selector, p.paths[0].mode, p.condition)
        };
        assert_eq!(
            path("g MATCH (a)-[e]->*(b) KEEP ANY SHORTEST COLUMNS (a.id)"),
            (Selector::Shortest(1), Mode::Walk, None)
        );
        assert_eq!(
            path("g MATCH (a)-[e]->*(b) KEEP SHORTEST 2 TRAIL PATHS WHERE a.id = 1 COLUMNS (a.id)"),
            (
                Selector::Shortest(2),
                Mode::Trail,
                Some("a.id = 1".to_string())
            )
        );
        // After WHERE too, as #409 found it written.
        assert_eq!(
            path("g MATCH (a)-[e]->*(b) WHERE a.id = 1 KEEP ACYCLIC COLUMNS (a.id)"),
            (Selector::All, Mode::Acyclic, Some("a.id = 1".to_string()))
        );
        // A mode before the path and a selector in KEEP.
        assert_eq!(
            path("g MATCH TRAIL (a)-[e]->*(b) KEEP ALL SHORTEST COLUMNS (a.id)"),
            (Selector::AllShortest, Mode::Trail, None)
        );
        // ONE ROW PER MATCH is the default; a property named keep is not KEEP.
        assert_eq!(
            path("g MATCH (a)-[e]->(b) WHERE a.keep = 1 ONE ROW PER MATCH COLUMNS (a.id)"),
            (Selector::All, Mode::Walk, Some("a.keep = 1".to_string()))
        );
        assert_eq!(
            path("g MATCH (a)-[e]->(b) ONE ROW PER MATCH"),
            (Selector::All, Mode::Walk, None)
        );
        for (body, expected) in [
            (
                "g MATCH ANY SHORTEST (a)-[e]->*(b) KEEP ANY SHORTEST COLUMNS (a.id)",
                "both before it and in KEEP",
            ),
            (
                "g MATCH (a)-[e]->*(b) KEEP COLUMNS (a.id)",
                "KEEP takes a path selector or path mode",
            ),
            (
                "g MATCH (a)-[e]->*(b) ONE ROW PER STEP (v1, v2) COLUMNS (a.id)",
                "ONE ROW PER STEP takes three variables",
            ),
            (
                "g MATCH (a)-[e]->*(b) ONE ROW PER VERTEX COLUMNS (a.id)",
                "ONE ROW PER VERTEX names its variables, as ONE ROW PER VERTEX (x)",
            ),
            (
                "g MATCH (a)-[e]->*(b) ONE ROW PER STEP (x, s, x) COLUMNS (a.id)",
                "ONE ROW PER STEP names 'x' twice",
            ),
            (
                "g MATCH p = (a)-[e]->*(b) ONE ROW PER VERTEX (x) IN (p, q) COLUMNS (a.id)",
                "IN takes one path for now",
            ),
            (
                "g MATCH (a WHERE a.id = 1 KEEP TRAIL)-[e]->*(b) COLUMNS (a.id)",
                "KEEP goes after the whole pattern",
            ),
        ] {
            let message = parse(body).unwrap_err().to_string();
            assert!(message.contains(expected), "{body}\n{message}");
        }
        // ONE ROW PER VERTEX and STEP: the variables, and the path if named.
        let p = parse("g MATCH p = (a)-[e]->*(b) ONE ROW PER STEP (x, s, y) IN (p)").unwrap();
        assert_eq!(
            p.rows,
            Some(Rows {
                vars: vec!["x".to_string(), "s".to_string(), "y".to_string()],
                path: Some("p".to_string()),
            })
        );
        assert_eq!(p.columns, "\"x\".*, \"s\".*, \"y\".*");
        let p = parse("g MATCH (a)-[e]->*(b) WHERE a.id = 1 ONE ROW PER VERTEX (v) COLUMNS (v.id)");
        let rows = p.unwrap().rows.expect("the clause");
        assert_eq!((rows.clause(), rows.path), ("ONE ROW PER VERTEX", None));
    }

    #[test]
    fn graph_predicates_are_rewritten_to_calls() {
        let p = parse(
            "g MATCH (a)-[k]->(b) WHERE k IS LABELED \"studyAt\" AND a IS NOT LABELED Person \
             AND a IS SOURCE OF k AND NOT b IS NOT DESTINATION OF k AND a.name IS NOT NULL \
             COLUMNS (a IS LABELED x AS l)",
        )
        .unwrap();
        assert_eq!(
            p.condition.as_deref(),
            Some(
                "__ursa_is_labeled(k, 'studyAt') AND (NOT __ursa_is_labeled(a, 'person')) \
                 AND __ursa_is_source(a, k) AND NOT (NOT __ursa_is_destination(b, k)) \
                 AND a.name IS NOT NULL"
            )
        );
        assert_eq!(p.columns, "__ursa_is_labeled(a, 'x') AS l");
        // A disjunction is labeled with any of them (#412).
        let p = parse("g MATCH (a) WHERE a IS NOT LABELED x|\"Y\" AND a.id > 0 COLUMNS (a.id)")
            .unwrap();
        assert_eq!(
            p.condition.as_deref(),
            Some("(NOT (__ursa_is_labeled(a, 'x') OR __ursa_is_labeled(a, 'Y'))) AND a.id > 0")
        );
        let message = parse("g MATCH (a) WHERE a IS LABELED x&y COLUMNS (a.id)")
            .unwrap_err()
            .to_string();
        assert!(message.contains("(#412)"), "{message}");
    }

    #[test]
    fn label_disjunctions_and_any_label() {
        let p = parse("g MATCH (a:x|\"Y\")-[e IS %]->(b IS z|x) COLUMNS (a.id)").unwrap();
        let labels: Vec<Vec<String>> = p.paths[0]
            .elements
            .iter()
            .map(|e| match e {
                Element::Node(spec) | Element::Edge(spec, ..) => spec.labels.clone(),
            })
            .collect();
        assert_eq!(
            labels,
            vec![
                vec!["x".to_string(), "Y".to_string()],
                vec![ANY_LABEL.to_string()],
                vec!["z".to_string(), "x".to_string()],
            ]
        );
    }

    #[test]
    fn cypher_habits_are_refused_with_the_sql_pgq_form() {
        for (body, expected) in [
            (
                "g MATCH (a:Person {name: 'Daniel'}) COLUMNS (a.id)",
                "property maps ({…}) are Cypher; write the condition with WHERE, as (a:Person WHERE a.name = 'Daniel')",
            ),
            (
                "g MATCH (:Person {name: 'Daniel', age: f(1, 2)}) COLUMNS (a.id)",
                "as (a:Person WHERE a.name = 'Daniel' AND a.age = f(1, 2))",
            ),
            (
                "g MATCH (a)-[k:knows {since: 2020}]->(b) COLUMNS (a.id)",
                "as [k:knows WHERE k.since = 2020]",
            ),
            (
                "g MATCH (a)-[k:knows*1..3]->(b) COLUMNS (a.id)",
                "*1..3 inside an edge's brackets is Cypher's range; in SQL/PGQ the quantifier follows the edge: write -[k:knows]->{1,3}",
            ),
            ("g MATCH (a)-[k*]->(b) COLUMNS (a.id)", "write -[k]->+"),
            ("g MATCH (a)-[:knows*2]-(b) COLUMNS (a.id)", "write -[:knows]-{2}"),
            ("g MATCH (a)<-[k*..4]-(b) COLUMNS (a.id)", "write <-[k]-{1,4}"),
            ("g MATCH (a)-[k * 2..]->(b) COLUMNS (a.id)", "write -[k]->{2,}"),
        ] {
            let message = parse(body).unwrap_err().to_string();
            assert!(message.contains(expected), "{body}\n{message}");
        }
    }
}
