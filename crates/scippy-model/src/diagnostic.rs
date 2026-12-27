//! Diagnostics: the non-fatal problems of a run, and the files that a run did not index.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::loss::LossReason;

/// How serious a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    /// The stable text of the severity: the name of the variant.
    pub fn code(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
            Self::Info => "Info",
        }
    }
}

/// The pipeline stage that raised a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Discover,
    Parse,
    Resolve,
    Identity,
}

impl Stage {
    /// The stable text of the stage: the name of the variant.
    pub fn code(self) -> &'static str {
        match self {
            Self::Discover => "Discover",
            Self::Parse => "Parse",
            Self::Resolve => "Resolve",
            Self::Identity => "Identity",
        }
    }
}

/// A non-fatal problem. The index can still be valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub stage: Stage,
    /// Project-relative path of the file, when the problem belongs to one file.
    pub file: Option<String>,
    /// Byte span in the file, when the problem belongs to one span.
    pub range: Option<(u32, u32)>,
    /// Stable machine-readable identifier, for example `symlink-skipped`.
    pub code: &'static str,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        };
        write!(f, "{severity}[{}]", self.code)?;
        if let Some(file) = &self.file {
            write!(f, " {file}")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// A file that the run accepted for indexing and did not index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LostFile {
    /// The project-relative path.
    pub path: String,
    /// The id of the language pack that accepts the file, when one pack does.
    pub pack: Option<String>,
    /// Why the run did not index the file. The code of the reason is the code of the diagnostic
    /// that reports it.
    pub reason: LossReason,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_are_the_debug_text_and_the_text_form() {
        for severity in [Severity::Error, Severity::Warning, Severity::Info] {
            assert_eq!(severity.code(), format!("{severity:?}"));
            assert_eq!(
                serde_json::to_string(&severity).unwrap(),
                format!("\"{}\"", severity.code())
            );
        }
        for stage in [
            Stage::Discover,
            Stage::Parse,
            Stage::Resolve,
            Stage::Identity,
        ] {
            assert_eq!(stage.code(), format!("{stage:?}"));
            assert_eq!(
                serde_json::from_str::<Stage>(&format!("\"{}\"", stage.code())).unwrap(),
                stage
            );
        }
    }
}
