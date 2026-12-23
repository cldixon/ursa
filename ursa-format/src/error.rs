//! The one error type of the crate.

use std::fmt;

/// What can go wrong reading or writing a graph index.
///
/// A reader never panics on a malformed file: every problem with the bytes
/// is [`Error::Corrupt`], [`Error::Unsupported`] or [`Error::Limit`].
#[derive(Debug)]
pub enum Error {
    /// The bytes could not be read or written.
    Io(std::io::Error),
    /// The file is not a graph index, is damaged, or was cut short.
    Corrupt(String),
    /// The file is well formed but needs a reader newer than this one: a
    /// later major version, or a feature bit this reader does not know.
    Unsupported(String),
    /// The file asks for more than the reader's limits allow (a page, a
    /// prelude or a metadata section larger than the caps in
    /// [`crate::io::Limits`]).
    Limit(String),
    /// The caller's input is wrong (a writer's argument, an unknown table).
    Invalid(String),
    /// A commit lost the race for its manifest number: another writer
    /// committed first. Read the table again and retry.
    Conflict,
    /// A named object does not exist in the store.
    NotFound(String),
}

/// `Result` with this crate's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::Corrupt(m) => write!(f, "corrupt graph index: {m}"),
            Error::Unsupported(m) => write!(f, "unsupported graph index: {m}"),
            Error::Limit(m) => write!(f, "graph index over a reader limit: {m}"),
            Error::Invalid(m) => write!(f, "invalid input: {m}"),
            Error::Conflict => write!(f, "commit conflict: another writer committed first"),
            Error::NotFound(m) => write!(f, "not found: {m}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// An [`Error::Corrupt`] from a format string.
macro_rules! corrupt {
    ($($arg:tt)*) => {
        $crate::error::Error::Corrupt(format!($($arg)*))
    };
}
pub(crate) use corrupt;

/// An [`Error::Invalid`] from a format string.
macro_rules! invalid {
    ($($arg:tt)*) => {
        $crate::error::Error::Invalid(format!($($arg)*))
    };
}
pub(crate) use invalid;
