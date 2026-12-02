//! Where in a statement's text an error is (URSA-24).
//!
//! [`locate`] finds the part of the SQL an error is about, as a
//! [`SourceSpan`]: data, not text, so the CLI can draw it under the line
//! (`ursa_shell`'s `diagnostic` module), `--format json` can carry it as
//! fields, and the session protocol's error replies can carry it too.
//!
//! What it reads, in order:
//!
//! - A location in the message, "at Line: L, Column: C": sqlparser's syntax
//!   errors, and `ursa-sql`'s own for `CREATE PROPERTY GRAPH`. The span is
//!   the token there.
//! - A location in a `GRAPH_TABLE` body, which the engine's pattern parser
//!   puts on its errors as a [`Diagnostic`] (see
//!   [`ursa_engine::graph::pattern::BODY_DIAGNOSTIC`]); the body is found in
//!   the statement again, as the rewrite found it.
//! - The name an error is about: an unknown column, table or function, a
//!   graph function's parameter or argument, a quoted name. DataFusion's
//!   planner errors carry a span only for some of these, and only for the
//!   text it parsed (which Ursa may have rewritten), so the name is matched
//!   to its token in the user's text; a DataFusion [`Diagnostic`]'s span
//!   picks which occurrence when it names one.

use std::ops::Range;

use datafusion::common::{Diagnostic, SchemaError};
use datafusion::error::DataFusionError;
use datafusion::sql::sqlparser::dialect::Dialect;
use datafusion::sql::sqlparser::tokenizer::{Location, Token, Tokenizer};

use crate::parser::byte_offset;

/// A part of some text: where it starts and ends, as lines and columns, as
/// bytes and as UTF-16 code units (what a browser's editor counts).
///
/// Lines and columns start at 1, and columns count characters, as
/// sqlparser's do. The end is exclusive: the place just after the last
/// character. A span may be empty (`start == end`): a place, such as the end
/// of the text where a statement stopped too early.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    /// Byte offsets in the text.
    pub start: usize,
    pub end: usize,
    /// UTF-16 offsets in the text.
    pub start_utf16: usize,
    pub end_utf16: usize,
}

impl SourceSpan {
    /// The span of `text[range]`. `range` is clamped to the text and to
    /// character boundaries.
    pub fn of_bytes(text: &str, range: Range<usize>) -> SourceSpan {
        let start = floor_boundary(text, range.start);
        let end = floor_boundary(text, range.end).max(start);
        let (line, column) = line_column(text, start);
        let (end_line, end_column) = line_column(text, end);
        SourceSpan {
            line,
            column,
            end_line,
            end_column,
            start,
            end,
            start_utf16: utf16_len(&text[..start]),
            end_utf16: utf16_len(&text[..end]),
        }
    }

    /// The span between two places of `text`, each a 1-based line and
    /// column (in characters), or `None` if either is not in the text.
    pub fn of_lines(
        text: &str,
        (line, column): (usize, usize),
        (end_line, end_column): (usize, usize),
    ) -> Option<SourceSpan> {
        let at = |line: usize, column: usize| {
            byte_offset(text, Location::new(line as u64, column as u64))
        };
        Some(SourceSpan::of_bytes(
            text,
            at(line, column)?..at(end_line, end_column)?,
        ))
    }

    /// This span, found in `part`, moved to the text `part` is a piece of:
    /// `part` starts at byte `at` of `text`.
    pub fn within(&self, text: &str, at: usize) -> SourceSpan {
        SourceSpan::of_bytes(text, at + self.start..at + self.end)
    }

    /// This span, found in a piece of `text` that starts at the beginning of
    /// its line `lines + 1` (a statement of a script that has `lines` lines
    /// before it), moved to `text`. `None` if it is not in `text`.
    pub fn below(&self, text: &str, lines: usize) -> Option<SourceSpan> {
        SourceSpan::of_lines(
            text,
            (self.line + lines, self.column),
            (self.end_line + lines, self.end_column),
        )
    }
}

/// Where in `sql` the error `err` is, for a statement at `within` (bytes of
/// `sql`). A location the message gives ("at Line: L, Column: C") is in
/// `sql`; the names an error is about are looked for in `within` only, so
/// that the statement that failed is the one marked. `dialect` is the
/// session's, for reading `sql` as the parser did.
pub fn locate(
    sql: &str,
    within: Range<usize>,
    err: &DataFusionError,
    dialect: &dyn Dialect,
) -> Option<SourceSpan> {
    let message = ursa_engine::user_message(err);
    let tokens = Tokens::new(sql, dialect);
    let within = floor_boundary(sql, within.start)..floor_boundary(sql, within.end);
    if let Some(span) = tokens
        .as_ref()
        .and_then(|t| in_graph_table(sql, t, &within, err))
    {
        return Some(span);
    }
    // A location or an end in a GRAPH_TABLE's message is in a piece of its
    // body (a condition), not in the statement.
    let in_body = message.starts_with("in GRAPH_TABLE: ");
    if let Some(span) = in_body
        .then(|| in_condition(sql, tokens.as_ref(), &within, &message))
        .flatten()
    {
        return Some(span);
    }
    if let Some((line, column)) = message_location(&message).filter(|_| !in_body) {
        let start = byte_offset(sql, Location::new(line as u64, column as u64))?;
        let end = tokens
            .as_ref()
            .and_then(|t| t.starting_at(start))
            .map_or_else(|| one_character(sql, start), |t| t.end);
        return Some(SourceSpan::of_bytes(sql, start..end));
    }
    // sqlparser gives no location for the end of the text: "found: EOF".
    if message.contains("found: EOF") && !in_body {
        let end = within.start + sql[within.clone()].trim_end().len();
        return Some(SourceSpan::of_bytes(sql, end..end));
    }
    let tokens = tokens?;
    let hinted = diagnostic_spans(err)
        .filter_map(|s| byte_offset(sql, location(s.start)))
        .collect::<Vec<_>>();
    let range = target(&message, err)
        .and_then(|target| target.find(&tokens, &within, &hinted))
        .or_else(|| {
            // "graph 'g' has no vertex label 'persn'": the last name is what
            // the message is about.
            let names: Vec<String> = quoted_names(&message).collect();
            names
                .iter()
                .rev()
                .find_map(|name| tokens.name(name, &within).first().cloned())
        })?;
    Some(SourceSpan::of_bytes(sql, range))
}

/// `message` without the location sqlparser puts in it (" at Line: L,
/// Column: C"), for when the location is shown another way.
pub fn without_location(message: &str) -> String {
    let Some((at, len)) = location_text(message) else {
        return message.to_string();
    };
    format!("{}{}", &message[..at], &message[at + len..])
}

/// The last "Line: L, Column: C" in `message`.
fn message_location(message: &str) -> Option<(usize, usize)> {
    let (at, _) = location_text(message)?;
    let rest = message[at..].trim_start_matches(" at ");
    let rest = rest.strip_prefix("Line: ")?;
    let (line, rest) = rest.split_once(", Column: ")?;
    let column: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((line.parse().ok()?, column.parse().ok()?))
}

/// Where the last " at Line: L, Column: C" (or "Line: L, Column: C") is in
/// `message`, and its length.
fn location_text(message: &str) -> Option<(usize, usize)> {
    let line_at = message.rfind("Line: ")?;
    let rest = &message[line_at + "Line: ".len()..];
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = rest[digits..].strip_prefix(", Column: ")?;
    let column = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || column == 0 {
        return None;
    }
    let end = line_at + "Line: ".len() + digits + ", Column: ".len() + column;
    let start = if message[..line_at].ends_with(" at ") {
        line_at - " at ".len()
    } else {
        line_at
    };
    Some((start, end - start))
}

/// The next character's bytes at `at`, or none at the end of the text.
fn one_character(sql: &str, at: usize) -> usize {
    sql[at..].chars().next().map_or(at, |c| at + c.len_utf8())
}

/// The spans DataFusion's diagnostics in `err` give (not the engine's
/// `GRAPH_TABLE` ones, which are in the body's text).
fn diagnostic_spans(err: &DataFusionError) -> impl Iterator<Item = datafusion::common::Span> {
    let mut spans = Vec::new();
    for diagnostic in diagnostics(err) {
        if diagnostic.message != ursa_engine::graph::pattern::BODY_DIAGNOSTIC {
            spans.extend(diagnostic.span);
        }
    }
    spans.into_iter()
}

/// The diagnostics in `err` and the errors it wraps, outermost first.
fn diagnostics(err: &DataFusionError) -> Vec<&Diagnostic> {
    let mut out = Vec::new();
    let mut at = Some(err);
    while let Some(e) = at {
        at = match e {
            DataFusionError::Diagnostic(d, inner) => {
                out.push(d.as_ref());
                Some(inner.as_ref())
            }
            DataFusionError::Context(_, inner) => Some(inner.as_ref()),
            DataFusionError::Shared(inner) => Some(inner.as_ref()),
            DataFusionError::External(e) => e.downcast_ref::<DataFusionError>(),
            DataFusionError::ArrowError(e, _) => match e.as_ref() {
                datafusion::arrow::error::ArrowError::ExternalError(e) => {
                    e.downcast_ref::<DataFusionError>()
                }
                _ => None,
            },
            DataFusionError::Collection(errs) => errs.first(),
            _ => None,
        };
    }
    out
}

/// The schema error at the root of `err`, if any.
fn field_not_found(err: &DataFusionError) -> Option<&datafusion::common::Column> {
    let mut at = Some(err);
    while let Some(e) = at {
        at = match e {
            DataFusionError::SchemaError(e, _) => {
                return match e.as_ref() {
                    SchemaError::FieldNotFound { field, .. } => Some(field),
                    _ => None,
                }
            }
            DataFusionError::Diagnostic(_, inner) | DataFusionError::Context(_, inner) => {
                Some(inner.as_ref())
            }
            DataFusionError::Shared(inner) => Some(inner.as_ref()),
            DataFusionError::External(e) => e.downcast_ref::<DataFusionError>(),
            _ => None,
        };
    }
    None
}

/// A span inside a `GRAPH_TABLE` body, from the engine's diagnostic: its
/// location is in the body's text, which starts where the rewrite found it.
fn in_graph_table(
    sql: &str,
    tokens: &Tokens,
    within: &Range<usize>,
    err: &DataFusionError,
) -> Option<SourceSpan> {
    let span = diagnostics(err)
        .into_iter()
        .find(|d| d.message == ursa_engine::graph::pattern::BODY_DIAGNOSTIC)?
        .span?;
    let body = tokens
        .graph_table_bodies()
        .into_iter()
        .find(|b| b.start >= within.start && b.end <= within.end)?;
    let text = &sql[body.clone()];
    let start = byte_offset(text, location(span.start))?;
    let end = byte_offset(text, location(span.end))?.max(start);
    Some(SourceSpan::of_bytes(
        sql,
        body.start + start..body.start + end,
    ))
}

/// A syntax error in a `GRAPH_TABLE`'s condition or `COLUMNS`, which the
/// engine parses on its own: "in GRAPH_TABLE: sql parser error: … at Line: 1,
/// Column: 8 in 'a.id = = 3'" (or "… in COLUMNS (a.id +)"). The location is
/// in the condition's text, found again in the statement.
fn in_condition(
    sql: &str,
    tokens: Option<&Tokens>,
    within: &Range<usize>,
    message: &str,
) -> Option<SourceSpan> {
    let condition = if let Some(at) = message.rfind(" in COLUMNS (") {
        message[at + " in COLUMNS (".len()..].strip_suffix(')')?
    } else {
        let at = message.rfind(" in '")?;
        message[at + " in '".len()..].strip_suffix('\'')?
    };
    if condition.is_empty() {
        return None;
    }
    let start = within.start + sql[within.clone()].find(condition)?;
    let end = start + condition.len();
    let at = match message_location(message) {
        Some((line, column)) => {
            start + byte_offset(condition, Location::new(line as u64, column as u64))?
        }
        None if message.contains("found: EOF") => end,
        None => return Some(SourceSpan::of_bytes(sql, start..end)),
    };
    let until = match tokens.and_then(|t| t.starting_at(at)) {
        _ if at >= end => at,
        Some(token) => token.end.min(end),
        None => one_character(sql, at).min(end),
    };
    Some(SourceSpan::of_bytes(sql, at..until))
}

/// What an error is about, as its message (or its type) names it.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// A name, maybe qualified (`t.x`, `edges.csv`): its last parts.
    Name(Vec<String>),
    /// A call of a function: its name.
    Call(String),
    /// The last time a name is written.
    Last(String),
    /// A named argument of a call: the function and the parameter;
    /// `value` for the argument's value rather than its name, `nth` for
    /// the nth time the name is given.
    Arg {
        function: String,
        param: String,
        value: bool,
        nth: usize,
    },
    /// An argument by position of a call (0 is the first).
    Positional { function: String, nth: usize },
    /// The first argument of a call that is not named.
    Unnamed(String),
    /// What an edge table's endpoint references in `CREATE PROPERTY GRAPH`:
    /// `SOURCE KEY (src) REFERENCES v (id)`, the side (`SOURCE` or
    /// `DESTINATION`), the key and the vertex table named. The vertex table
    /// and its column, when given.
    References {
        side: String,
        key: String,
        vertex: String,
    },
}

impl Target {
    fn find(
        &self,
        tokens: &Tokens,
        within: &Range<usize>,
        hinted: &[usize],
    ) -> Option<Range<usize>> {
        match self {
            Target::Name(parts) => {
                // The longest qualified form the statement has: `edges.csv`
                // for 'datafusion.edges.csv', `pg` for 'datafusion.public.pg'.
                (0..parts.len()).find_map(|skip| {
                    let found = tokens.paths(&parts[skip..], within);
                    found
                        .iter()
                        .find(|r| hinted.contains(&r.start))
                        .or(found.first())
                        .cloned()
                })
            }
            Target::Call(name) => tokens.call(name, within).map(|(name, _)| name),
            Target::Last(name) => tokens.name(name, within).pop(),
            Target::Arg {
                function,
                param,
                value,
                nth,
            } => {
                let (_, args) = tokens.call(function, within)?;
                let arg = args
                    .iter()
                    .filter(|a| a.name.as_ref().is_some_and(|n| n.0 == *param))
                    .nth(*nth)?;
                if *value {
                    Some(arg.value.clone())
                } else {
                    arg.name.as_ref().map(|n| n.1.clone())
                }
            }
            Target::Positional { function, nth } => {
                let (name, args) = tokens.call(function, within)?;
                Some(args.get(*nth).map_or(name, |a| a.value.clone()))
            }
            Target::References { side, key, vertex } => {
                let i = (0..tokens.tokens.len()).find(|&i| {
                    tokens.inside(i, within)
                        && tokens.is_name(i, side)
                        && tokens.is_name(i + 1, "KEY")
                        && tokens.is(i + 2, &Token::LParen)
                        && tokens.is_name(i + 3, key)
                        && tokens.is(i + 4, &Token::RParen)
                        && tokens.is_name(i + 5, "REFERENCES")
                        && tokens.is_name(i + 6, vertex)
                })? + 6;
                let start = tokens.tokens[i].1.start;
                let last = if tokens.is(i + 1, &Token::LParen) && tokens.is(i + 3, &Token::RParen) {
                    i + 3
                } else {
                    i
                };
                Some(start..tokens.tokens[last].1.end)
            }
            Target::Unnamed(function) => {
                let (name, args) = tokens.call(function, within)?;
                Some(
                    args.iter()
                        .skip(1)
                        .find(|a| a.name.is_none())
                        .map_or(name, |a| a.value.clone()),
                )
            }
        }
    }
}

/// What `err` (whose message is `message`) is about, if its message is one
/// whose shape says.
fn target(message: &str, err: &DataFusionError) -> Option<Target> {
    use ursa_engine::error::matched;
    let quoted = |rest: &str| rest.split_once('\'').map(|(name, _)| name.to_string());
    // The function a message about a call starts with: "pagerank() …",
    // "pagerank(damping =>) …".
    let function = |m: &str| {
        let end = m.find('(')?;
        let name = &m[..end];
        (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_'))
            .then(|| name.to_string())
    };
    if let Some(field) = field_not_found(err) {
        let mut parts: Vec<String> = field
            .relation
            .as_ref()
            .map(|r| r.to_vec())
            .unwrap_or_default();
        parts.push(field.name.clone());
        return Some(Target::Name(parts));
    }
    if let Some(rest) = message.strip_prefix(matched::INVALID_FUNCTION) {
        return quoted(rest).map(Target::Call);
    }
    if let Some(rest) = message.strip_prefix(matched::TABLE_NOT_FOUND_START) {
        let (name, _) = rest.split_once(matched::TABLE_NOT_FOUND_END)?;
        return Some(Target::Name(split_name(name)));
    }
    if let Some(rest) = message.strip_prefix("No field named ") {
        let name = rest.split(['.', '\n']).next().unwrap_or(rest);
        return Some(Target::Name(vec![name.trim_matches('"').to_string()]));
    }
    // CREATE PROPERTY GRAPH's KEY and PROPERTIES columns
    // (ursa_engine::graph::define): "SOURCE KEY column 'srcx' not found in
    // table 'edges.csv'; did you mean 'src'?". The column, not the table.
    if let Some((_, rest)) = message.split_once("column '") {
        if let Some((column, _)) = rest.split_once("' not found in table '") {
            return Some(Target::Name(vec![column.to_string()]));
        }
    }
    // An endpoint's REFERENCES (ursa_engine::graph::define): "SOURCE KEY
    // (src) REFERENCES v (id), but the vertex table is …", "DESTINATION KEY
    // (dst) of edge table 'e' REFERENCES w, which is not …". What it names.
    for side in ["SOURCE", "DESTINATION"] {
        let Some(rest) = message
            .strip_prefix(side)
            .and_then(|r| r.strip_prefix(" KEY ("))
        else {
            continue;
        };
        let Some((key, rest)) = rest.split_once(')') else {
            continue;
        };
        let rest = match rest.strip_prefix(" of edge table '") {
            Some(r) => r.split_once("' ").map_or(r, |(_, r)| r),
            None => rest.trim_start(),
        };
        if let Some(rest) = rest.strip_prefix("REFERENCES ") {
            let vertex = rest.split([' ', ',']).next().unwrap_or(rest);
            return Some(Target::References {
                side: side.to_string(),
                key: key.to_string(),
                vertex: vertex.to_string(),
            });
        }
    }
    // GRAPH_TABLE's (ursa_engine::graph::relation and pattern).
    if let Some(rest) = message.strip_prefix("in GRAPH_TABLE: ") {
        // "node 'a' has no property 'nope'"
        for kind in ["node '", "edge '"] {
            if let Some(rest) = rest.strip_prefix(kind) {
                let var = quoted(rest)?;
                if let Some((_, after)) = rest.split_once("' has no property '") {
                    return Some(Target::Name(vec![var, quoted(after)?]));
                }
            }
        }
        // "graph 'g' has no vertex table or vertex label 'persn' (for 'a')"
        for kind in [
            "has no vertex table or vertex label '",
            "has no edge table or edge label '",
        ] {
            if let Some((_, after)) = rest.split_once(kind) {
                return Some(Target::Name(vec![quoted(after)?]));
            }
        }
        // "'p' is a path variable, and a path cannot be a column": in COLUMNS.
        if let Some(rest) = rest.strip_prefix('\'') {
            let (name, after) = rest.split_once('\'')?;
            if after.starts_with(" is a path variable") {
                return Some(Target::Last(name.to_string()));
            }
        }
    }
    // The graph functions' messages (ursa_engine::graph::functions).
    if let Some(at) = message.find("there is no graph function '") {
        return quoted(&message[at + "there is no graph function '".len()..]).map(Target::Call);
    }
    // A nested call's message: "algorithms(): pagerank() has no parameter …".
    let message = match function(message) {
        Some(f) => message[f.len()..].strip_prefix("(): ").unwrap_or(message),
        None => message,
    };
    if let Some(f) = function(message) {
        let after = &message[f.len()..];
        if let Some(rest) = after
            .strip_prefix("() has no parameter '")
            .or_else(|| after.strip_prefix("() has no option '"))
        {
            return Some(Target::Arg {
                function: f,
                param: quoted(rest)?,
                value: false,
                nth: 0,
            });
        }
        if let Some(rest) = after.strip_prefix("() was given '") {
            return Some(Target::Arg {
                function: f,
                param: quoted(rest)?,
                value: false,
                nth: 1,
            });
        }
        if after.starts_with("() takes its parameters by name") {
            return Some(Target::Unnamed(f));
        }
        if let Some(rest) = after.strip_prefix('(') {
            // "f(p =>) must be …", "f(p => 'x') is not supported".
            if let Some((param, _)) = rest.split_once(" =>") {
                if param.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    return Some(Target::Arg {
                        function: f,
                        param: param.to_string(),
                        value: true,
                        nth: 0,
                    });
                }
            }
        }
        if after.starts_with("() ") {
            return Some(Target::Call(f));
        }
    }
    if let Some(rest) = message.strip_prefix("the first argument of ") {
        let f = function(rest)?;
        return Some(Target::Positional {
            function: f,
            nth: 0,
        });
    }
    // "pagerank is a table function, not a scalar one: …"
    match message.split_once(" is a table function") {
        Some((name, _)) if !name.contains(' ') => Some(Target::Call(name.to_string())),
        _ => None,
    }
}

/// A dotted name's parts, with quotes taken off: `datafusion.public."T"`.
fn split_name(name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quoted = false;
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                part.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            '.' if !quoted => parts.push(std::mem::take(&mut part)),
            c => part.push(c),
        }
    }
    parts.push(part);
    parts
}

/// The names `message` puts in single quotes, in its first line, in order,
/// up to a suggestion ("did you mean 'x'?"), which names what the statement
/// should have said rather than what it says.
fn quoted_names(message: &str) -> impl Iterator<Item = String> + '_ {
    let first = message.lines().next().unwrap_or("");
    let first = first
        .find("did you mean")
        .or_else(|| first.find("Did you mean"))
        .map_or(first, |at| &first[..at]);
    first
        .split('\'')
        .skip(1)
        .step_by(2)
        .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
        .map(str::to_string)
}

/// One argument of a call: its name and the name's bytes, if it is named
/// (`name => value`), and its value's bytes.
#[derive(Debug, Clone)]
struct CallArg {
    name: Option<(String, Range<usize>)>,
    value: Range<usize>,
}

/// The tokens of the text, without whitespace and comments, with their
/// bytes.
struct Tokens {
    tokens: Vec<(Token, Range<usize>)>,
}

/// One token's bytes.
struct TokenAt {
    end: usize,
}

impl Tokens {
    fn new(sql: &str, dialect: &dyn Dialect) -> Option<Tokens> {
        let tokens = Tokenizer::new(dialect, sql)
            .tokenize_with_location()
            .ok()?
            .into_iter()
            .filter(|t| !matches!(t.token, Token::Whitespace(_) | Token::EOF))
            .filter_map(|t| {
                let start = byte_offset(sql, t.span.start)?;
                let end = byte_offset(sql, t.span.end)?;
                Some((t.token, start..end))
            })
            .collect();
        Some(Tokens { tokens })
    }

    /// The token that starts at byte `at`.
    fn starting_at(&self, at: usize) -> Option<TokenAt> {
        self.tokens
            .iter()
            .find(|(_, r)| r.start == at)
            .map(|(_, r)| TokenAt { end: r.end })
    }

    /// Whether token `i` is the word `name`: unquoted, in any case; quoted,
    /// exactly.
    fn is_name(&self, i: usize, name: &str) -> bool {
        match self.tokens.get(i).map(|(t, _)| t) {
            Some(Token::Word(w)) if w.quote_style.is_none() => w.value.eq_ignore_ascii_case(name),
            Some(Token::Word(w)) => w.value == name,
            _ => false,
        }
    }

    fn is(&self, i: usize, token: &Token) -> bool {
        self.tokens.get(i).is_some_and(|(t, _)| t == token)
    }

    fn inside(&self, i: usize, within: &Range<usize>) -> bool {
        self.tokens
            .get(i)
            .is_some_and(|(_, r)| r.start >= within.start && r.end <= within.end)
    }

    /// Each place `parts` is written as a dotted name (`a . b`), not as
    /// part of a longer one.
    fn paths(&self, parts: &[String], within: &Range<usize>) -> Vec<Range<usize>> {
        if parts.is_empty() {
            return Vec::new();
        }
        let n = parts.len() * 2 - 1;
        (0..self.tokens.len())
            .filter(|&i| self.inside(i, within) && self.inside(i + n - 1, within))
            .filter(|&i| {
                parts
                    .iter()
                    .enumerate()
                    .all(|(k, part)| self.is_name(i + 2 * k, part))
                    && (1..parts.len()).all(|k| self.is(i + 2 * k - 1, &Token::Period))
                    && !(i > 0 && self.is(i - 1, &Token::Period))
                    && !self.is(i + n, &Token::Period)
            })
            .map(|i| self.tokens[i].1.start..self.tokens[i + n - 1].1.end)
            .chain(self.string_literal(parts, within))
            .collect()
    }

    /// A quoted file name (`'edges.csv'`) whose text is the dotted `parts`.
    fn string_literal(&self, parts: &[String], within: &Range<usize>) -> Option<Range<usize>> {
        let joined = parts.join(".");
        self.tokens
            .iter()
            .enumerate()
            .find_map(|(i, (t, r))| match t {
                Token::SingleQuotedString(s) if *s == joined && self.inside(i, within) => {
                    Some(r.clone())
                }
                _ => None,
            })
    }

    /// Each word or string literal in `within` that is `name`.
    fn name(&self, name: &str, within: &Range<usize>) -> Vec<Range<usize>> {
        self.tokens
            .iter()
            .enumerate()
            .filter_map(|(i, (t, r))| {
                if !self.inside(i, within) {
                    return None;
                }
                match t {
                    Token::Word(_) if self.is_name(i, name) => Some(r.clone()),
                    Token::SingleQuotedString(s) if s == name => Some(r.clone()),
                    _ => None,
                }
            })
            .collect()
    }

    /// The first call of `function` in `within`: its name's bytes and its
    /// arguments.
    fn call(&self, function: &str, within: &Range<usize>) -> Option<(Range<usize>, Vec<CallArg>)> {
        let at = (0..self.tokens.len()).find(|&i| {
            self.inside(i, within)
                && self.is_name(i, function)
                && self.is(i + 1, &Token::LParen)
                && !(i > 0 && self.is(i - 1, &Token::Period))
        })?;
        let mut args = Vec::new();
        let mut depth = 0usize;
        let mut start = at + 2;
        let mut i = at + 2;
        while i < self.tokens.len() {
            match &self.tokens[i].0 {
                Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
                Token::RParen if depth == 0 => {
                    args.extend(self.arg(start, i));
                    break;
                }
                Token::RParen | Token::RBracket | Token::RBrace => depth = depth.saturating_sub(1),
                Token::Comma if depth == 0 => {
                    args.extend(self.arg(start, i));
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        Some((self.tokens[at].1.clone(), args))
    }

    /// The argument of tokens `from..to`.
    fn arg(&self, from: usize, to: usize) -> Option<CallArg> {
        if from >= to {
            return None;
        }
        let named = to - from >= 3
            && self.is(from + 1, &Token::RArrow)
            && matches!(self.tokens[from].0, Token::Word(_));
        let (name, value_from) = if named {
            let Token::Word(w) = &self.tokens[from].0 else {
                return None;
            };
            let name = if w.quote_style.is_none() {
                w.value.to_lowercase()
            } else {
                w.value.clone()
            };
            (Some((name, self.tokens[from].1.clone())), from + 2)
        } else {
            (None, from)
        };
        Some(CallArg {
            name,
            value: self.tokens[value_from].1.start..self.tokens[to - 1].1.end,
        })
    }

    /// The bytes of each `GRAPH_TABLE ( body )`'s body, trimmed, as
    /// [`crate::graph_table`] rewrites it.
    fn graph_table_bodies(&self) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.tokens.len() {
            let open = if self.is_name(i, "GRAPH_TABLE") && self.is(i + 1, &Token::LParen) {
                i + 1
            } else if self.is_name(i, "GRAPH")
                && self.is_name(i + 1, "TABLE")
                && self.is(i + 2, &Token::LParen)
            {
                i + 2
            } else {
                i += 1;
                continue;
            };
            let mut depth = 0usize;
            let mut close = None;
            for j in open..self.tokens.len() {
                match self.tokens[j].0 {
                    Token::LParen => depth += 1,
                    Token::RParen => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(j);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let Some(close) = close else { break };
            if close > open + 1 {
                out.push(self.tokens[open + 1].1.start..self.tokens[close - 1].1.end);
            }
            i = close + 1;
        }
        out
    }
}

/// DataFusion's location as sqlparser's.
fn location(at: datafusion::common::Location) -> Location {
    Location::new(at.line, at.column)
}

/// The 1-based line and column (in characters) of byte `at` of `text`.
fn line_column(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, text[line_start..at].chars().count() + 1)
}

fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// `at`, moved back to a character boundary of `text` and into it.
fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use datafusion::sql::sqlparser::dialect::GenericDialect;

    use super::*;

    fn span_text<'a>(sql: &'a str, err: &DataFusionError) -> Option<&'a str> {
        let span = locate(sql, 0..sql.len(), err, &GenericDialect {})?;
        Some(&sql[span.start..span.end])
    }

    fn plan(message: &str) -> DataFusionError {
        DataFusionError::Plan(message.to_string())
    }

    #[test]
    fn spans_count_lines_columns_bytes_and_utf16() {
        let text = "SELECT 'é'\nFROM 😀x";
        let x = text.find('x').unwrap();
        let span = SourceSpan::of_bytes(text, x..x + 1);
        assert_eq!((span.line, span.column), (2, 7));
        assert_eq!((span.end_line, span.end_column), (2, 8));
        assert_eq!(span.start, x);
        // é is one UTF-16 unit, 😀 two.
        assert_eq!(span.start_utf16, 11 + 5 + 2);
        assert_eq!(span.end_utf16 - span.start_utf16, 1);
        assert_eq!(SourceSpan::of_lines(text, (2, 7), (2, 8)), Some(span));
        assert_eq!(SourceSpan::of_lines(text, (3, 1), (3, 2)), None);
        // Moved below two lines of a script, and into a longer text.
        let script = "-- a\n-- b\nSELECT 'é'\nFROM 😀x";
        let below = span.below(script, 2).unwrap();
        assert_eq!(&script[below.start..below.end], "x");
        assert_eq!((below.line, below.column), (4, 7));
        let inside = span.within(script, 10);
        assert_eq!(&script[inside.start..inside.end], "x");
    }

    #[test]
    fn a_syntax_error_marks_the_token_at_its_location() {
        let sql = "SELECT a,\n  FROM t";
        let err = plan("syntax error: Expected: an expression, found: FROM at Line: 2, Column: 3");
        assert_eq!(span_text(sql, &err), Some("FROM"));
        // At the end of the text: an empty span there.
        let sql = "SELECT 1 +";
        let err = plan("syntax error: Expected: an expression, found: EOF at Line: 1, Column: 11");
        let span = locate(sql, 0..sql.len(), &err, &GenericDialect {}).unwrap();
        assert_eq!((span.start, span.end, span.column), (10, 10, 11));
        assert_eq!(
            without_location(
                "multi-column keys are not supported yet at Line: 2, Column: 36; KEY takes one"
            ),
            "multi-column keys are not supported yet; KEY takes one"
        );
        assert_eq!(without_location("no location"), "no location");
    }

    #[test]
    fn names_are_found_in_the_statement() {
        let sql = "SELECT lenght(name) FROM t";
        assert_eq!(
            span_text(
                sql,
                &plan("Invalid function 'lenght'.\nDid you mean 'length'?")
            ),
            Some("lenght")
        );
        let sql = "SELECT * FROM edges.csv";
        assert_eq!(
            span_text(sql, &plan("table 'datafusion.edges.csv' not found")),
            Some("edges.csv")
        );
        let sql = "SELECT * FROM pg";
        assert_eq!(
            span_text(
                sql,
                &plan("table 'datafusion.public.pg' not found; 'pg' is a graph")
            ),
            Some("pg")
        );
        let sql = "SELECT nme FROM t WHERE x = 'nme'";
        assert_eq!(
            span_text(sql, &plan("No field named nme.\nValid fields are t.name.")),
            Some("nme")
        );
        // A quoted name the message gives: a file that cannot be read.
        let sql = "SELECT * FROM 'nope.csv'";
        assert_eq!(
            span_text(sql, &plan("cannot read 'nope.csv': no such file")),
            Some("'nope.csv'")
        );
        // A KEY column of CREATE PROPERTY GRAPH: the column, not its table,
        // and never the suggestion, though the statement has it too.
        let sql = "CREATE PROPERTY GRAPH g EDGE TABLES ('e.csv' SOURCE KEY (srcx) \
                   DESTINATION KEY (src))";
        let err = plan("SOURCE KEY column 'srcx' not found in table 'e.csv'; did you mean 'src'?");
        assert_eq!(span_text(sql, &err), Some("srcx"));
        // An endpoint's REFERENCES: what it names, on the side the message
        // says, though the other side names the same table.
        let sql = "CREATE PROPERTY GRAPH g VERTEX TABLES (n) EDGE TABLES (e \
                   SOURCE KEY (src) REFERENCES n (id) DESTINATION KEY (dst) REFERENCES n (idx))";
        let err = plan(
            "DESTINATION KEY (dst) REFERENCES n (idx), but the vertex table is n KEY (id); \
             REFERENCES must name the vertex table and its key",
        );
        assert_eq!(span_text(sql, &err), Some("n (idx)"));
        let sql = "CREATE PROPERTY GRAPH g VERTEX TABLES (n, m) EDGE TABLES (e \
                   SOURCE KEY (src) REFERENCES nq DESTINATION KEY (dst) REFERENCES n)";
        let err = plan(
            "SOURCE KEY (src) of edge table 'e' REFERENCES nq, which is not a vertex table \
             of the graph; its vertex tables are n, m",
        );
        assert_eq!(span_text(sql, &err), Some("nq"));
        let sql = "SELECT * FROM t JOIN u USING (id)";
        let err = plan("cannot join 'u' here; did you mean 't'?");
        assert_eq!(span_text(sql, &err), Some("u"));
        // Nothing to go on.
        assert_eq!(span_text("SELECT 1", &plan("division by zero")), None);
    }

    #[test]
    fn graph_function_arguments_are_found() {
        let sql = "SELECT * FROM pagerank(g, dampnig => 0.8, max_iter => 3)";
        let err = plan("pagerank() has no parameter 'dampnig'; did you mean 'damping'?");
        assert_eq!(span_text(sql, &err), Some("dampnig"));
        let sql = "SELECT * FROM pagerank(g, damping => 1.5 + 1)";
        let err = plan("pagerank(damping =>) must be between 0 and 1; got 2.5");
        assert_eq!(span_text(sql, &err), Some("1.5 + 1"));
        let sql = "SELECT * FROM pagerank(g, tol => 1, tol => 2)";
        let err = plan("pagerank() was given 'tol' more than once");
        assert_eq!(&sql[sql.rfind("tol").unwrap()..][..3], "tol");
        let span = locate(sql, 0..sql.len(), &err, &GenericDialect {}).unwrap();
        assert_eq!(span.start, sql.rfind("tol").unwrap());
        let sql = "SELECT * FROM pagerank(g, 0.9)";
        let err = plan("pagerank() takes its parameters by name, as name => value; got 0.9");
        assert_eq!(span_text(sql, &err), Some("0.9"));
        let sql = "SELECT * FROM degree('karate')";
        let err = plan("the first argument of degree() must be the name of a graph; got 'karate'");
        assert_eq!(span_text(sql, &err), Some("'karate'"));
        let sql = "SELECT * FROM pagerenk(g)";
        let err = plan("there is no graph function 'pagerenk'; did you mean 'pagerank'?");
        assert_eq!(span_text(sql, &err), Some("pagerenk"));
        // A nested call's message, and a read function's option.
        let sql = "SELECT * FROM algorithms(g, pagerank(dampng => 0.5))";
        let err =
            plan("algorithms(): pagerank() has no parameter 'dampng'; did you mean 'damping'?");
        assert_eq!(span_text(sql, &err), Some("dampng"));
        let sql = "SELECT * FROM read_csv('a.csv', qoute => '\"')";
        let err = plan("read_csv() has no option 'qoute'; did you mean 'quote'?");
        assert_eq!(span_text(sql, &err), Some("qoute"));
        let sql = "SELECT pagerank(g)";
        let err = plan("pagerank is a table function, not a scalar one: call it in FROM");
        assert_eq!(span_text(sql, &err), Some("pagerank"));
    }

    #[test]
    fn only_the_failing_statement_is_searched() {
        let sql = "SELECT nope FROM a; SELECT nope FROM b";
        let second = sql.find("; ").unwrap() + 2;
        let err = plan("No field named nope.");
        let span = locate(sql, second..sql.len(), &err, &GenericDialect {}).unwrap();
        assert_eq!(span.start, sql.rfind("nope").unwrap());
    }

    #[test]
    fn graph_table_bodies_are_found() {
        let sql = "SELECT * FROM GRAPH_TABLE ( g MATCH (a)-[e]->(b) COLUMNS (a.id) ) x";
        let tokens = Tokens::new(sql, &GenericDialect {}).unwrap();
        let bodies = tokens.graph_table_bodies();
        assert_eq!(bodies.len(), 1);
        assert_eq!(
            &sql[bodies[0].clone()],
            "g MATCH (a)-[e]->(b) COLUMNS (a.id)"
        );
    }

    #[test]
    fn graph_table_errors_are_found_in_the_body() {
        // A condition the engine parses on its own: its location is in it.
        let sql = "FROM GRAPH_TABLE (g MATCH (a)-[e]->(b) WHERE a.id = = 3 COLUMNS (a.id))";
        let err = plan(
            "in GRAPH_TABLE: sql parser error: Expected: an expression, found: = at Line: 1, \
             Column: 8 in 'a.id = = 3'",
        );
        let span = locate(sql, 0..sql.len(), &err, &GenericDialect {}).unwrap();
        assert_eq!(span.start, sql.find("= 3").unwrap());
        let err = plan(
            "in GRAPH_TABLE: sql parser error: Expected: an expression, found: EOF in COLUMNS \
             (a.id +)",
        );
        let sql = "FROM GRAPH_TABLE (g MATCH (a) COLUMNS (a.id +))";
        let span = locate(sql, 0..sql.len(), &err, &GenericDialect {}).unwrap();
        assert_eq!(
            (span.start, span.end),
            (sql.find("+)").unwrap() + 1, sql.find("+)").unwrap() + 1)
        );
        // The pattern parser's diagnostic: a span in the body.
        let sql = "SELECT 1;\nFROM GRAPH_TABLE ( g MATCH (a) WHERE x WHERE y )";
        let body = "g MATCH (a) WHERE x WHERE y";
        let at = body.rfind("WHERE").unwrap();
        let location = |o: usize| datafusion::common::Location {
            line: 1,
            column: o as u64 + 1,
        };
        let err = plan("in GRAPH_TABLE: a pattern takes one WHERE").with_diagnostic(
            Diagnostic::new_error(
                ursa_engine::graph::pattern::BODY_DIAGNOSTIC,
                Some(datafusion::common::Span::new(
                    location(at),
                    location(at + 5),
                )),
            ),
        );
        let span = locate(sql, 10..sql.len(), &err, &GenericDialect {}).unwrap();
        assert_eq!((span.line, span.column), (2, 40));
        assert_eq!(&sql[span.start..span.end], "WHERE");
        // Properties and labels.
        let sql = "FROM GRAPH_TABLE (g MATCH (a:Persn) COLUMNS (a.nope))";
        let err = plan("in GRAPH_TABLE: node 'a' has no property 'nope'; its properties are id");
        assert_eq!(span_text(sql, &err), Some("a.nope"));
        let err =
            plan("in GRAPH_TABLE: graph 'g' has no vertex table or vertex label 'persn' (for 'a')");
        assert_eq!(span_text(sql, &err), Some("Persn"));
    }

    #[test]
    fn names_split_on_dots_outside_quotes() {
        assert_eq!(split_name("a.\"b.c\".d"), ["a", "b.c", "d"]);
        assert_eq!(split_name("x"), ["x"]);
    }
}
