//! Errors of the two store projections.

use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug)]
pub enum StoreError {
    Io { path: PathBuf, source: io::Error },
    Storage(String),
    RootSetMismatch { stored: String, requested: String },
    Incomplete,
    Serialize(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Storage(message) => write!(f, "storage failed: {message}"),
            Self::RootSetMismatch { stored, requested } => {
                write!(f, "the store holds the root set {stored}, not {requested}")
            }
            Self::Incomplete => write!(f, "the analysis is incomplete: it lost input"),
            Self::Serialize(m) => write!(f, "serialization failed: {m}"),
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
