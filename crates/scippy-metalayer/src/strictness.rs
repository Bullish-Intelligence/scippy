//! The strictness of a publication, and the one check that applies it.
//!
//! [`Strictness::check`] is the only check. Every caller that writes output calls it with the
//! analysis result before it opens a writer. A refusal writes no facts and no file.
//!
//! Strictness decides only about input loss. A limited search is a separate fact: the result
//! says `analysis_exact: false`, and no strictness refuses it.

use scippy_core::{AnalysisResult, ScippyError};

use crate::scope::{Scope, ScopeResult, check_result};

/// When the run refuses lost input.
#[derive(Clone, Debug, Default)]
pub enum Strictness {
    /// The run never refuses for lost input.
    #[default]
    Off,
    /// The run refuses when it lost any input: the result has `input_complete` false.
    Run,
    /// The run refuses only when it lost input inside the selection. Lost input outside it
    /// does not matter. The database then records `strict` as false, because the revision does
    /// not hold the selection.
    Scope(Scope),
}

/// Why a strictness check stopped the run.
#[derive(Debug)]
pub struct Refusal {
    /// The lost input inside the selection, for a refusal of [`Strictness::Scope`]. `None` for a
    /// refusal of [`Strictness::Run`].
    pub scope: Option<Box<ScopeResult>>,
}

impl Refusal {
    /// The error of the refusal.
    pub fn error(&self) -> ScippyError {
        ScippyError::Incomplete
    }
}

impl Strictness {
    /// The strictness of the flags `--strict` and `--strict-scope`. A selection implies a
    /// strict run, and it narrows the check.
    pub fn from_flags(strict: bool, scope: &[String]) -> Result<Self, String> {
        if !scope.is_empty() {
            return Ok(Self::Scope(Scope::new(scope)?));
        }
        Ok(if strict { Self::Run } else { Self::Off })
    }

    /// Refuse a result that lost input, as the strictness says. It reads the lost input only.
    pub fn check(&self, result: &AnalysisResult) -> Result<(), Refusal> {
        match self {
            Self::Off => Ok(()),
            Self::Run if result.input_complete() => Ok(()),
            Self::Run => Err(Refusal { scope: None }),
            Self::Scope(scope) => {
                let checked = check_result(scope, result);
                if checked.complete() {
                    Ok(())
                } else {
                    Err(Refusal {
                        scope: Some(Box::new(checked)),
                    })
                }
            }
        }
    }

    /// The check of the selection for a result that passed [`check`](Self::check). It is `None`
    /// for a strictness without a selection.
    pub fn selection(&self, result: &AnalysisResult) -> Option<ScopeResult> {
        match self {
            Self::Scope(scope) => Some(check_result(scope, result)),
            Self::Off | Self::Run => None,
        }
    }

    /// The `strict` flag that the revision records: true for [`Strictness::Run`] only.
    pub fn recorded(&self) -> bool {
        matches!(self, Self::Run)
    }
}
