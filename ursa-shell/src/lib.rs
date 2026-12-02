//! Ursa's shell, apart from the terminal.
//!
//! The `ursa` CLI and the browser shell run the same shell: [`shell::Shell`]
//! takes a line at a time and runs dot-commands and SQL, [`table`] draws
//! results as DuckDB's box tables, and [`print`] writes the other output
//! formats (both write a nested value's text as [`text`] says), and
//! [`highlight`] colours what is typed. The host owns the screen: line editing, history and Ctrl-C are
//! `ursa-cli`'s (rustyline) in a terminal and the page's (xterm.js) in a
//! browser.

pub mod diagnostic;
pub mod highlight;
pub mod input;
pub mod print;
pub mod session;
pub mod shell;
pub mod table;
pub mod text;
mod timer;
