//! Errors that stop an indexing run.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// A fatal error. Non-fatal problems use [`crate::Diagnostic`] instead.
#[derive(Debug)]
pub enum ScippyError {
    /// The project root is missing, unreadable, or not a directory.
    InvalidRoot { path: PathBuf, reason: String },
    /// A symbol breaks the SCIP symbol grammar.
    InvalidSymbol { symbol: String, reason: String },
    /// A byte span does not fit the source text of its document.
    InvalidRange {
        path: String,
        start_byte: u32,
        end_byte: u32,
        reason: &'static str,
    },
    /// Two distinct declarations claim one symbol.
    SymbolCollision { symbol: String, detail: String },
    /// A file system operation failed.
    Io { path: PathBuf, source: io::Error },
    /// Protobuf serialization failed.
    Serialize(String),
    /// A language pack could not read a required configuration. The run reads and writes nothing.
    Prepare(PrepareError),
    /// A file that configures the run cannot be used: `scippy.toml` or an ignore file. The run
    /// reads and writes nothing.
    Config(String),
}

impl fmt::Display for ScippyError {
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
            Self::SymbolCollision { symbol, detail } => {
                write!(f, "symbol collision for {symbol:?}: {detail}")
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Serialize(message) => write!(f, "serialization failed: {message}"),
            Self::Prepare(error) => write!(f, "{error}"),
            Self::Config(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for ScippyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Prepare(error) => Some(error),
            _ => None,
        }
    }
}

impl From<scippy_model::SymbolError> for ScippyError {
    fn from(error: scippy_model::SymbolError) -> Self {
        Self::InvalidSymbol {
            symbol: error.symbol,
            reason: error.reason,
        }
    }
}

impl From<scippy_scip::ScipError> for ScippyError {
    fn from(error: scippy_scip::ScipError) -> Self {
        use scippy_scip::ScipError as E;
        match error {
            E::InvalidRoot { path, reason } => Self::InvalidRoot { path, reason },
            E::InvalidRange {
                path,
                start_byte,
                end_byte,
                reason,
            } => Self::InvalidRange {
                path,
                start_byte,
                end_byte,
                reason,
            },
            E::Io { path, source } => Self::Io { path, source },
            E::Serialize(message) => Self::Serialize(message),
        }
    }
}

/// A pack could not read a required configuration. The message names the cause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrepareError {
    /// The id of the pack.
    pub pack: String,
    pub message: String,
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the {} pack cannot prepare: {}", self.pack, self.message)
    }
}

impl std::error::Error for PrepareError {}
