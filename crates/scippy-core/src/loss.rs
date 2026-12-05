//! Input loss and the one completeness rule.
//!
//! A producer that loses input creates an [`InputLoss`] at once. The record says where the loss
//! lies and why. A run has complete input when it has no loss.
//!
//! [`lost_inside`] is the one function that decides completeness. Analysis, the strict check of
//! a selection, and publication all call it.

use serde::{Deserialize, Serialize};

use crate::project::ProjectRelativePath;
use crate::report::{Diagnostic, Severity, Stage};

/// Where a loss lies.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LossScope {
    /// A file or a folder prefix, relative to the project root. An extra root is a path prefix:
    /// the file `src/a.py` of the root `repo` has the path `repo/src/a.py`.
    Path(ProjectRelativePath),
    /// Input that the run cannot place under a path. It overlaps every selection.
    Run,
}

/// Input that a run lost.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InputLoss {
    pub scope: LossScope,
    /// A stable code, such as the code of the diagnostic that reports the loss.
    pub reason: String,
}

/// Input that a producer lost: the loss record and its diagnostic, made together.
///
/// This is the one constructor of a lost input. A producer gives it to a sink (`lose` of the
/// walker, of the report, of `ExtraFiles`, or of `NativeOutput`). A sink has no way to take a
/// loss record without its diagnostic, so no producer can emit one without the other. The
/// record and the diagnostic share the code: the code of the diagnostic is the reason of the
/// loss.
#[derive(Clone, Debug)]
pub struct InputProblem {
    diagnostic: Diagnostic,
    loss: InputLoss,
}

impl InputProblem {
    /// A lost input with the loss at `scope` and a diagnostic of `code` at `file`.
    ///
    /// `file` is the path that the diagnostic names. It can differ from the scope: the loss of
    /// a name that a producer cannot use lies at the parent folder, and the diagnostic has no
    /// path.
    pub fn new(
        severity: Severity,
        stage: Stage,
        code: &'static str,
        scope: LossScope,
        file: Option<String>,
        message: String,
    ) -> Self {
        Self {
            diagnostic: Diagnostic {
                severity,
                stage,
                file,
                range: None,
                code,
                message,
            },
            loss: InputLoss {
                scope,
                reason: code.to_owned(),
            },
        }
    }

    /// A lost input at `path`: the loss and the diagnostic name the same path. The loss lies in
    /// the run when `path` is not a valid project path.
    pub fn at(
        severity: Severity,
        stage: Stage,
        code: &'static str,
        path: &str,
        message: String,
    ) -> Self {
        let scope = InputLoss::at_text(path, code).scope;
        Self::new(severity, stage, code, scope, Some(path.to_owned()), message)
    }

    /// The diagnostic that reports the loss.
    pub fn diagnostic(&self) -> &Diagnostic {
        &self.diagnostic
    }

    /// The loss record.
    pub fn loss(&self) -> &InputLoss {
        &self.loss
    }

    pub(crate) fn into_parts(self) -> (Diagnostic, InputLoss) {
        (self.diagnostic, self.loss)
    }
}

/// The reason of the loss that the result constructor adds for an error diagnostic that no
/// producer explained.
pub const UNCLASSIFIED_ERROR: &str = "unclassified-error";

impl InputLoss {
    /// A loss at a path.
    pub fn at(path: ProjectRelativePath, reason: &str) -> Self {
        Self {
            scope: LossScope::Path(path),
            reason: reason.to_owned(),
        }
    }

    /// A loss that lies at `path`, or in the whole run when `path` is not a valid project path.
    pub fn at_text(path: &str, reason: &str) -> Self {
        match ProjectRelativePath::new(path) {
            Ok(path) => Self::at(path, reason),
            Err(_) => Self::run(reason),
        }
    }

    /// A loss that no path holds.
    pub fn run(reason: &str) -> Self {
        Self {
            scope: LossScope::Run,
            reason: reason.to_owned(),
        }
    }

    /// The path of the loss, or `None` for a run loss.
    pub fn path(&self) -> Option<&str> {
        match &self.scope {
            LossScope::Path(path) => Some(path.as_str()),
            LossScope::Run => None,
        }
    }
}

impl LossScope {
    /// A loss overlaps a selection when either path is a prefix of the other, by whole segments.
    /// A run loss overlaps every selection. The empty selection prefix selects the whole project.
    pub fn overlaps(&self, selection: &str) -> bool {
        match self {
            Self::Run => true,
            Self::Path(path) => {
                prefix_of(selection, path.as_str()) || prefix_of(path.as_str(), selection)
            }
        }
    }
}

/// `prefix` is a prefix of `path` by whole segments. The empty prefix matches every path.
fn prefix_of(prefix: &str, path: &str) -> bool {
    prefix.is_empty()
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The losses that overlap a selection of path prefixes. The empty prefix selects the whole
/// project.
///
/// This is the one completeness function. The input is complete for the selection when it
/// returns nothing.
pub fn lost_inside<'a, S: AsRef<str>>(
    losses: &'a [InputLoss],
    selection: &[S],
) -> Vec<&'a InputLoss> {
    losses
        .iter()
        .filter(|l| selection.iter().any(|s| l.scope.overlaps(s.as_ref())))
        .collect()
}

/// The input of the whole run is complete: it has no loss.
pub fn input_complete(losses: &[InputLoss]) -> bool {
    lost_inside(losses, &[""]).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str) -> InputLoss {
        InputLoss::at_text(path, "x")
    }

    #[test]
    fn a_prefix_overlaps_by_whole_segments() {
        let losses = [at("repo"), at("a/b.py"), at("ab/c.py")];
        let names = |selection: &[&str]| -> Vec<&str> {
            lost_inside(&losses, selection)
                .into_iter()
                .filter_map(InputLoss::path)
                .collect()
        };
        // A loss inside the selection, and a selection inside a lost root.
        assert_eq!(names(&["repo"]), ["repo"]);
        assert_eq!(names(&["repo/src/deep"]), ["repo"]);
        assert_eq!(names(&["a"]), ["a/b.py"]);
        assert_eq!(names(&["a/b.py"]), ["a/b.py"]);
        assert!(names(&["a/b.pyc"]).is_empty());
        assert!(names(&["rep"]).is_empty());
        assert_eq!(names(&[""]).len(), 3);
    }

    #[test]
    fn a_run_loss_overlaps_every_selection() {
        let losses = [InputLoss::run("non-utf8-path")];
        assert!(!lost_inside(&losses, &["anywhere"]).is_empty());
        assert!(!input_complete(&losses));
        assert!(input_complete(&[]));
    }

    #[test]
    fn a_bad_path_is_a_run_loss() {
        assert_eq!(at("").scope, LossScope::Run);
        assert_eq!(at("a//b").scope, LossScope::Run);
    }
}
