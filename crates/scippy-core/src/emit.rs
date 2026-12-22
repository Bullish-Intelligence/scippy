//! SCIP encoding lives in the `scippy-scip` edge crate. This module keeps the old paths of
//! the pipeline and maps its errors.

pub(crate) use scippy_scip::{Document, Occurrence, ScipInput, SymbolInfo};

use crate::error::ScippyError;

pub(crate) fn encode(index: ScipInput) -> Result<Vec<u8>, ScippyError> {
    scippy_scip::encode(index).map_err(Into::into)
}

pub fn write_scip(output: &std::path::Path, bytes: &[u8]) -> Result<(), ScippyError> {
    scippy_scip::write_scip(output, bytes).map_err(Into::into)
}

pub(crate) fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), ScippyError> {
    scippy_scip::write_atomic(path, bytes).map_err(Into::into)
}
