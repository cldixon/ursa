//! An error drawn under the line of SQL it is about, as rustc draws its
//! errors (URSA-24):
//!
//! ```text
//! Error: Invalid function 'lenght'.
//!  --> <command>:1:8
//!   |
//! 1 | SELECT lenght(name) FROM t
//!   |        ^^^^^^
//!   = hint: Did you mean 'length'?
//! ```
//!
//! The first line is the message's first line; the message's other lines
//! follow the drawing, each after `=`. Where it is comes from
//! [`ursa_sql::span::locate`], as a [`SourceSpan`]; [`json`] gives the same as
//! fields, for `--format json`.

use serde_json::{json, Value};
use ursa_sql::span::SourceSpan;

use crate::highlight::{ERROR, RESET};

/// The gutter's colour (`-->`, `|`, line numbers): blue, as rustc's.
const GUTTER: &str = "\x1b[1;34m";
/// The carets' colour.
const CARETS: &str = "\x1b[1;31m";

/// A line longer than this many characters is cut to a window around the
/// span, so the carets stay under it on a terminal that wraps.
const MAX_LINE: usize = 120;
/// How many characters of the line the window keeps before the span.
const BEFORE: usize = 40;

/// The error `message` drawn at `span` of `text`, which is called `source`
/// (`<command>`, a file's path). Ends with a newline. With `color`, ANSI
/// escapes colour it.
pub fn render(message: &str, source: &str, text: &str, span: &SourceSpan, color: bool) -> String {
    let paint = |code: &str, s: &str| {
        if color {
            format!("{code}{s}{RESET}")
        } else {
            s.to_string()
        }
    };
    let mut lines = message.lines();
    let headline = lines.next().unwrap_or("");
    let number = span.line.to_string();
    let pad = " ".repeat(number.len());
    let mut out = String::new();
    out.push_str(&paint(ERROR, &format!("Error: {headline}")));
    out.push('\n');
    out.push_str(&format!(
        "{pad}{} {source}:{}:{}\n",
        paint(GUTTER, "-->"),
        span.line,
        span.column
    ));
    let bar = paint(GUTTER, "|");
    out.push_str(&format!("{pad} {bar}\n"));
    let line = text.lines().nth(span.line - 1).unwrap_or("");
    // The span's characters on its first line: to its end, or the line's.
    let from = span.column - 1;
    let to = if span.end_line == span.line {
        span.end_column - 1
    } else {
        line.chars().count()
    };
    let (shown, from, to) = window(line, from, to.max(from));
    let (shown, from, to) = expand_tabs(&shown, from, to);
    out.push_str(&format!(
        "{} {bar} {}\n",
        paint(GUTTER, &number),
        shown.trim_end()
    ));
    let carets = "^".repeat((to - from).max(1));
    out.push_str(&format!(
        "{pad} {bar} {}{}\n",
        " ".repeat(from),
        paint(CARETS, &carets)
    ));
    for note in lines {
        let note = note.trim();
        if note.is_empty() {
            continue;
        }
        let note = if note.to_lowercase().starts_with("did you mean") {
            format!("hint: {note}")
        } else {
            note.to_string()
        };
        out.push_str(&format!("{pad} {} {note}\n", paint(GUTTER, "=")));
    }
    out
}

/// The error as JSON, for `--format json`: `{"error": {"message", "span"}}`,
/// `span` being where it is ([`span_json`], with `source`), when that is
/// known.
pub fn json(message: &str, located: Option<(&str, &SourceSpan)>) -> Value {
    let mut error = json!({"message": message});
    if let Some((source, span)) = located {
        let mut span = span_json(span);
        span["source"] = json!(source);
        error["span"] = span;
    }
    json!({ "error": error })
}

/// A span's fields: `line`, `column`, `end_line`, `end_column` (from 1,
/// columns in characters, the end exclusive), `start`, `end` (bytes) and
/// `start_utf16`, `end_utf16`.
pub fn span_json(span: &SourceSpan) -> Value {
    json!({
        "line": span.line,
        "column": span.column,
        "end_line": span.end_line,
        "end_column": span.end_column,
        "start": span.start,
        "end": span.end,
        "start_utf16": span.start_utf16,
        "end_utf16": span.end_utf16,
    })
}

/// `line`, cut to [`MAX_LINE`] characters around characters `from..to` with
/// `…` where it is cut, and where those characters are in what is kept.
fn window(line: &str, from: usize, to: usize) -> (String, usize, usize) {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= MAX_LINE {
        return (line.to_string(), from, to);
    }
    let start = from.saturating_sub(BEFORE);
    let end = (start + MAX_LINE).min(chars.len());
    let mut shown = String::new();
    let mut shift = start;
    if start > 0 {
        shown.push('…');
        shift -= 1;
    }
    shown.extend(&chars[start..end]);
    if end < chars.len() {
        shown.push('…');
    }
    let to = to.min(end);
    (
        shown,
        from - shift,
        to.saturating_sub(shift).max(from - shift),
    )
}

/// `line` with each tab as four spaces, and characters `from..to` moved to
/// match.
fn expand_tabs(line: &str, from: usize, to: usize) -> (String, usize, usize) {
    let mut shown = String::new();
    let (mut new_from, mut new_to) = (from, to);
    for (i, c) in line.chars().enumerate() {
        if c == '\t' {
            shown.push_str("    ");
            if i < from {
                new_from += 3;
            }
            if i < to {
                new_to += 3;
            }
        } else {
            shown.push(c);
        }
    }
    (shown, new_from, new_to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str, word: &str) -> SourceSpan {
        let at = text.find(word).unwrap();
        SourceSpan::of_bytes(text, at..at + word.len())
    }

    #[test]
    fn draws_the_line_and_carets() {
        let text = "SELECT lenght(name) FROM t";
        let drawn = render(
            "Invalid function 'lenght'.\nDid you mean 'length'?",
            "<command>",
            text,
            &span(text, "lenght"),
            false,
        );
        assert_eq!(
            drawn,
            "Error: Invalid function 'lenght'.\n \
             --> <command>:1:8\n  \
             |\n\
             1 | SELECT lenght(name) FROM t\n  \
             |        ^^^^^^\n  \
             = hint: Did you mean 'length'?\n"
        );
    }

    #[test]
    fn a_later_line_widens_the_gutter_and_tabs_line_up() {
        let text = format!("{}\tSELECT nope", "\n".repeat(11));
        let drawn = render(
            "No field named nope.",
            "q.sql",
            &text,
            &span(&text, "nope"),
            false,
        );
        assert_eq!(
            drawn,
            "Error: No field named nope.\n  \
             --> q.sql:12:9\n   \
             |\n\
             12 |     SELECT nope\n   \
             |            ^^^^\n"
        );
    }

    #[test]
    fn an_empty_span_gets_one_caret_and_colour_is_optional() {
        let text = "SELECT 1 +";
        let at = SourceSpan::of_bytes(text, 10..10);
        let drawn = render(
            "syntax error: Expected: an expression",
            "<command>",
            text,
            &at,
            false,
        );
        assert!(
            drawn.ends_with("1 | SELECT 1 +\n  |           ^\n"),
            "{drawn}"
        );
        let coloured = render("x", "<command>", text, &at, true);
        assert!(
            coloured.contains(ERROR) && coloured.contains(CARETS),
            "{coloured}"
        );
    }

    #[test]
    fn a_long_line_is_cut_around_the_span() {
        let text = format!("SELECT {} nope FROM t", "a, ".repeat(100));
        let drawn = render(
            "No field named nope.",
            "<command>",
            &text,
            &span(&text, "nope"),
            false,
        );
        let lines: Vec<&str> = drawn.lines().collect();
        let code = lines[3].strip_prefix("1 | ").unwrap();
        let carets = lines[4].strip_prefix("  | ").unwrap();
        assert!(
            code.starts_with('…') && code.chars().count() <= MAX_LINE + 2,
            "{code}"
        );
        let column = carets.find('^').unwrap();
        let shown: String = code.chars().skip(column).take(4).collect();
        assert_eq!(shown, "nope");
    }

    #[test]
    fn json_carries_the_span_as_fields() {
        let text = "SELECT nope";
        let value = json(
            "No field named nope.",
            Some(("<command>", &span(text, "nope"))),
        );
        assert_eq!(
            value,
            json!({"error": {"message": "No field named nope.", "span": {
                "source": "<command>", "line": 1, "column": 8, "end_line": 1, "end_column": 12,
                "start": 7, "end": 11, "start_utf16": 7, "end_utf16": 11,
            }}})
        );
        assert_eq!(json("boom", None), json!({"error": {"message": "boom"}}));
    }
}
