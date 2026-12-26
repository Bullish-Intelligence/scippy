//! The errors of the two databases.

use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug)]
pub enum StoreError {
    /// A file system operation failed.
    Io { path: PathBuf, source: io::Error },
    /// SQLite failed, or a stored value does not read.
    Storage(String),
    /// The file is no database of this kind, or it has another format version.
    Format(String),
    /// The database holds another project root.
    RootSetMismatch { stored: String, requested: String },
    /// A strict publish of a run that lost input.
    Incomplete,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Storage(message) => write!(f, "storage failed: {message}"),
            Self::Format(message) => f.write_str(message),
            Self::RootSetMismatch { stored, requested } => write!(
                f,
                "the database holds the root set {stored}, not {requested}"
            ),
            Self::Incomplete => write!(f, "the analysis is incomplete: it lost input"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
