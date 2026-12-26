//! The errors of the library.

use std::fmt;

use scippy_core::ScippyError;
use scippy_store::StoreError;

/// Why an operation failed.
#[derive(Debug)]
pub enum Error {
    /// The run could not index the project.
    Index(ScippyError),
    /// A database refused the publish or failed.
    Store(StoreError),
    /// The facts are published, and the SCIP file could not be written.
    ScipAfterPublish { revision: i64, error: ScippyError },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Index(error) => write!(f, "{error}"),
            Self::Store(error) => write!(f, "{error}"),
            Self::ScipAfterPublish { revision, error } => write!(
                f,
                "revision {revision} is committed, but the SCIP file failed: {error}"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Index(error) | Self::ScipAfterPublish { error, .. } => Some(error),
            Self::Store(error) => Some(error),
        }
    }
}

impl From<ScippyError> for Error {
    fn from(error: ScippyError) -> Self {
        Self::Index(error)
    }
}

impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}
