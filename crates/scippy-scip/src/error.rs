//! Errors at the SCIP edge.

use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug)]
pub enum ScipError {
    InvalidRoot {
        path: PathBuf,
        reason: String,
    },
    InvalidSymbol {
        symbol: String,
        reason: String,
    },
    InvalidRange {
        path: String,
        start_byte: u32,
        end_byte: u32,
        reason: &'static str,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Serialize(String),
}

impl fmt::Display for ScipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRoot { path, reason } => {
                write!(f, "invalid project root {}: {reason}", path.display())
            }
            Self::InvalidSymbol { symbol, reason } => {
                write!(f, "invalid symbol {symbol:?}: {reason}")
            }
            Self::InvalidRange {
                path,
                start_byte,
                end_byte,
                reason,
            } => write!(
                f,
                "invalid range {start_byte}..{end_byte} in {path}: {reason}"
            ),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Serialize(m) => write!(f, "serialization failed: {m}"),
        }
    }
}

impl std::error::Error for ScipError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
