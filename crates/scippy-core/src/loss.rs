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

/// Why a run lost input, or did not index a file. Each reason has a stable code. The code is
/// the code of the diagnostic that reports the loss, and the text that the database and the
/// output keep.
///
/// This is the one list of the reasons. A producer names a variant. No producer writes a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LossReason {
    /// A file fits the routes of two packs, so the run indexes it with neither.
    AmbiguousLanguage,
    /// The binding engine failed on a file.
    BindError,
    /// A file is larger than the input limit.
    FileTooLarge,
    /// The run reached the limit of the project input and skipped the rest.
    InputLimitReached,
    /// A path that the producer cannot use as a project path.
    InvalidPath,
    /// A file that is not valid UTF-8.
    InvalidUtf8,
    /// A manifest that cannot be read.
    ManifestError,
    /// A name that is not UTF-8.
    NonUtf8Path,
    /// An extra root whose files cannot be listed.
    RootListFailed,
    /// Two projects of one pack have the same root name.
    RootNameCollision,
    /// An extra root that does not exist or cannot be opened.
    RootUnavailable,
    /// Another file shadows the file, so no import reaches it. This is not lost input.
    ShadowedFile,
    /// A support file that cannot be read or parsed.
    SupportFileError,
    /// A symbolic link, which the run does not follow.
    SymlinkSkipped,
    /// A file with a syntax error.
    SyntaxError,
    /// An error diagnostic that no producer explained.
    UnclassifiedError,
    /// A folder that cannot be listed.
    UnreadableDirectory,
    /// A file that cannot be read.
    UnreadableFile,
    /// A file of a language with no engine.
    UnsupportedLanguage,
}

impl LossReason {
    /// Every reason, in the order of its code.
    pub const ALL: [Self; 19] = [
        Self::AmbiguousLanguage,
        Self::BindError,
        Self::FileTooLarge,
        Self::InputLimitReached,
        Self::InvalidPath,
        Self::InvalidUtf8,
        Self::ManifestError,
        Self::NonUtf8Path,
        Self::RootListFailed,
        Self::RootNameCollision,
        Self::RootUnavailable,
        Self::ShadowedFile,
        Self::SupportFileError,
        Self::SymlinkSkipped,
        Self::SyntaxError,
        Self::UnclassifiedError,
        Self::UnreadableDirectory,
        Self::UnreadableFile,
        Self::UnsupportedLanguage,
    ];

    /// The stable code of the reason.
    pub fn code(self) -> &'static str {
        match self {
            Self::AmbiguousLanguage => "ambiguous-language",
            Self::BindError => "bind-error",
            Self::FileTooLarge => "file-too-large",
            Self::InputLimitReached => "input-limit-reached",
            Self::InvalidPath => "invalid-path",
            Self::InvalidUtf8 => "invalid-utf8",
            Self::ManifestError => "manifest-error",
            Self::NonUtf8Path => "non-utf8-path",
            Self::RootListFailed => "root-list-failed",
            Self::RootNameCollision => "root-name-collision",
            Self::RootUnavailable => "root-unavailable",
            Self::ShadowedFile => "shadowed-file",
            Self::SupportFileError => "support-file-error",
            Self::SymlinkSkipped => "symlink-skipped",
            Self::SyntaxError => "syntax-error",
            Self::UnclassifiedError => "unclassified-error",
            Self::UnreadableDirectory => "unreadable-directory",
            Self::UnreadableFile => "unreadable-file",
            Self::UnsupportedLanguage => "unsupported-language",
        }
    }

    /// The reason with this code, or `None` for an unknown code.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.code() == code)
    }

    /// The status of a file that the run did not index, from the reason.
    ///
    /// - `shadowed`: another file shadows it, so no import reaches it. This is legal Python.
    /// - `failed`: Scippy accepted the file and an operation failed.
    /// - `skipped`: Scippy does not accept the file.
    pub fn file_status(self) -> &'static str {
        match self {
            Self::ShadowedFile => "shadowed",
            Self::UnreadableFile | Self::SyntaxError | Self::BindError => "failed",
            _ => "skipped",
        }
    }
}

/// The order of the codes, so that the order of a list of losses does not depend on the order
/// of the variants.
impl Ord for LossReason {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.code().cmp(other.code())
    }
}

impl PartialOrd for LossReason {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for LossReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

/// Input that a run lost.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InputLoss {
    pub scope: LossScope,
    pub reason: LossReason,
}

/// Input that a producer lost: the loss record and its diagnostic, made together.
///
/// This is the one constructor of a lost input. A producer gives it to a sink (`lose` of the
/// walker, of the report, of `ExtraFiles`, or of `NativeOutput`). A sink has no way to take a
/// loss record without its diagnostic, so no producer can emit one without the other. The
/// record and the diagnostic share the reason: the code of the diagnostic is the code of the
/// reason of the loss.
#[derive(Clone, Debug)]
pub struct InputProblem {
    diagnostic: Diagnostic,
    loss: InputLoss,
}

impl InputProblem {
    /// A lost input with the loss at `scope` and a diagnostic of the code of `reason` at `file`.
    ///
    /// `file` is the path that the diagnostic names. It can differ from the scope: the loss of
    /// a name that a producer cannot use lies at the parent folder, and the diagnostic has no
    /// path.
    pub fn new(
        severity: Severity,
        stage: Stage,
        reason: LossReason,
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
                code: reason.code(),
                message,
            },
            loss: InputLoss { scope, reason },
        }
    }

    /// A lost input at `path`: the loss and the diagnostic name the same path. The loss lies in
    /// the run when `path` is not a valid project path.
    pub fn at(
        severity: Severity,
        stage: Stage,
        reason: LossReason,
        path: &str,
        message: String,
    ) -> Self {
        let scope = InputLoss::at_text(path, reason).scope;
        Self::new(
            severity,
            stage,
            reason,
            scope,
            Some(path.to_owned()),
            message,
        )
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

impl InputLoss {
    /// A loss at a path.
    pub fn at(path: ProjectRelativePath, reason: LossReason) -> Self {
        Self {
            scope: LossScope::Path(path),
            reason,
        }
    }

    /// A loss that lies at `path`, or in the whole run when `path` is not a valid project path.
    pub fn at_text(path: &str, reason: LossReason) -> Self {
        match ProjectRelativePath::new(path) {
            Ok(path) => Self::at(path, reason),
            Err(_) => Self::run(reason),
        }
    }

    /// A loss that no path holds.
    pub fn run(reason: LossReason) -> Self {
        Self {
            scope: LossScope::Run,
            reason,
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
        InputLoss::at_text(path, LossReason::FileTooLarge)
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
        let losses = [InputLoss::run(LossReason::NonUtf8Path)];
        assert!(!lost_inside(&losses, &["anywhere"]).is_empty());
        assert!(!input_complete(&losses));
        assert!(input_complete(&[]));
    }

    #[test]
    fn a_bad_path_is_a_run_loss() {
        assert_eq!(at("").scope, LossScope::Run);
        assert_eq!(at("a//b").scope, LossScope::Run);
    }

    #[test]
    fn the_list_of_reasons_is_complete_sorted_and_agrees_with_serde() {
        // `match` in `code` has no wildcard, so a new variant fails to compile there. This test
        // checks that `ALL` lists each variant once, in the order of the codes.
        let codes: Vec<_> = LossReason::ALL.iter().map(|r| r.code()).collect();
        let mut sorted = codes.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(codes, sorted);
        for reason in LossReason::ALL {
            assert_eq!(LossReason::from_code(reason.code()), Some(reason));
            let json = serde_json::to_string(&reason).unwrap();
            assert_eq!(json, format!("\"{}\"", reason.code()));
            assert_eq!(serde_json::from_str::<LossReason>(&json).unwrap(), reason);
        }
        assert_eq!(LossReason::from_code("no-such-reason"), None);
    }

    #[test]
    fn the_order_of_reasons_follows_the_codes() {
        let mut reasons = vec![LossReason::UnreadableFile, LossReason::BindError];
        reasons.sort();
        assert_eq!(reasons, [LossReason::BindError, LossReason::UnreadableFile]);
    }

    #[test]
    fn the_status_of_a_file_follows_from_the_reason() {
        assert_eq!(LossReason::ShadowedFile.file_status(), "shadowed");
        for failed in [
            LossReason::UnreadableFile,
            LossReason::SyntaxError,
            LossReason::BindError,
        ] {
            assert_eq!(failed.file_status(), "failed");
        }
        assert_eq!(LossReason::FileTooLarge.file_status(), "skipped");
        assert_eq!(LossReason::UnsupportedLanguage.file_status(), "skipped");
    }
}
