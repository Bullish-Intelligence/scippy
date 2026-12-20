//! Strict by selection: which lost input overlaps a selection of paths.
//!
//! `input_complete` stays one bit for the whole run. A reader that needs only some paths asks a
//! narrower question: did the run lose input that its selection needs? The core function
//! `lost_inside` answers it for a list of losses. A loss at a path overlaps the selection when
//! either path is a prefix of the other, by whole segments. A loss of the whole run overlaps
//! every selection, so the check refuses. A silent pass would hide a loss that might lie inside
//! the selection.
//!
//! A selection is a list of path prefixes. A prefix matches whole path segments: `1_Projects`
//! matches `1_Projects/a.md` and does not match `1_Projects2/a.md`.

use scippy_core::{AnalysisResult, InputLoss, ScippyError, lost_inside};

use crate::View;
use crate::records::FileStatus;

/// A selection of project-relative path prefixes. It is never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    prefixes: Vec<String>,
}

impl Scope {
    /// Build a selection. A prefix has no leading `/`, no `..` segment, and no empty segment.
    /// A leading `./` and a trailing `/` are dropped. `.` selects the whole project.
    pub fn new<S: AsRef<str>>(prefixes: &[S]) -> Result<Self, String> {
        if prefixes.is_empty() {
            return Err("a strict scope needs at least one path prefix".to_string());
        }
        let mut out = Vec::new();
        for raw in prefixes {
            let raw = raw.as_ref();
            let mut text = raw;
            while let Some(rest) = text.strip_prefix("./") {
                text = rest;
            }
            let text = text.trim_end_matches('/');
            let text = if text == "." { "" } else { text };
            if text.starts_with('/') || text.split('/').any(|s| s == ".." || s == ".") {
                return Err(format!(
                    "the strict scope {raw:?} must be a path below the project root"
                ));
            }
            if !text.is_empty() && text.split('/').any(str::is_empty) {
                return Err(format!("the strict scope {raw:?} has an empty segment"));
            }
            if !out.iter().any(|p| p == text) {
                out.push(text.to_string());
            }
        }
        out.sort();
        Ok(Self { prefixes: out })
    }

    /// The normalized prefixes. The empty string selects the whole project.
    pub fn prefixes(&self) -> &[String] {
        &self.prefixes
    }

    /// True when a prefix selects the whole project. Such a selection refuses exactly when the
    /// run lost any input, as `--strict` does.
    pub fn selects_whole_project(&self) -> bool {
        self.prefixes.iter().any(String::is_empty)
    }
}

/// A loss that overlaps the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeLoss {
    /// `None` for a loss of the whole run. It overlaps every selection.
    pub path: Option<String>,
    pub reason: String,
}

/// A lost file inside the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeFile {
    pub path: String,
    pub status: String,
    pub reason: String,
}

/// A diagnostic that reports a loss inside the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeDiagnostic {
    pub code: String,
    /// `None` when the diagnostic has no path.
    pub path: Option<String>,
    pub message: String,
}

/// The result of the check for one selection.
///
/// `losses` is the answer of the one completeness function. `lost_files` and `diagnostics` name
/// the file rows and the diagnostics that explain those losses, as before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeResult {
    pub prefixes: Vec<String>,
    pub losses: Vec<ScopeLoss>,
    pub lost_files: Vec<ScopeFile>,
    pub diagnostics: Vec<ScopeDiagnostic>,
}

impl ScopeResult {
    /// True when the run lost nothing that the selection needs.
    pub fn complete(&self) -> bool {
        self.losses.is_empty()
    }

    /// The count of losses that have no path.
    pub fn pathless(&self) -> usize {
        self.losses.iter().filter(|l| l.path.is_none()).count()
    }

    /// The lines of a refusal. Each lost file and each diagnostic has one line. A loss that
    /// neither explains has a line of its own.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for f in &self.lost_files {
            out.push(format!("lost file {} ({}: {})", f.path, f.status, f.reason));
        }
        for d in &self.diagnostics {
            match &d.path {
                Some(path) => out.push(format!("{} at {path}: {}", d.code, d.message)),
                None => out.push(format!(
                    "{} with no path (it applies to every selection): {}",
                    d.code, d.message
                )),
            }
        }
        for l in &self.losses {
            let explained = self
                .lost_files
                .iter()
                .any(|f| explains(&l.path, &l.reason, Some(&f.path), &f.reason))
                || self
                    .diagnostics
                    .iter()
                    .any(|d| explains(&l.path, &l.reason, d.path.as_deref(), &d.code));
            if !explained {
                out.push(match &l.path {
                    Some(path) => format!("lost input at {path} ({})", l.reason),
                    None => format!(
                        "lost input with no path (it applies to every selection) ({})",
                        l.reason
                    ),
                });
            }
        }
        out
    }

    /// The JSON value of the result, for `--json`. `losses` is additive.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "prefixes": self.prefixes,
            "complete": self.complete(),
            "lost_files": self.lost_files.iter().map(|f| serde_json::json!({
                "path": f.path, "status": f.status, "reason": f.reason,
            })).collect::<Vec<_>>(),
            "diagnostics": self.diagnostics.iter().map(|d| serde_json::json!({
                "code": d.code, "path": d.path, "message": d.message,
            })).collect::<Vec<_>>(),
            "losses": self.losses.iter().map(|l| serde_json::json!({
                "path": l.path, "reason": l.reason,
            })).collect::<Vec<_>>(),
        })
    }
}

/// A file row or a diagnostic explains a loss when it has the reason of the loss as its code, and
/// its path is the path of the loss. A diagnostic with no path explains a loss of the whole run
/// only. It cannot say which folder it belongs to, so it never explains a loss at a path: the
/// output would list the diagnostic of another folder, and the loss line with its real path
/// would stay hidden.
fn explains(loss_path: &Option<String>, loss_reason: &str, path: Option<&str>, code: &str) -> bool {
    loss_reason == code && path == loss_path.as_deref()
}

/// One diagnostic as the check reads it.
struct Diag<'a> {
    code: &'a str,
    path: Option<&'a str>,
    message: &'a str,
}

/// Ask the one completeness function of the core which losses overlap the selection. Then name
/// the file rows (`lost`: path, status, reason) and the diagnostics that explain them.
fn evaluate<'a>(
    scope: &Scope,
    losses: &[InputLoss],
    lost: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    diagnostics: impl IntoIterator<Item = Diag<'a>>,
) -> ScopeResult {
    let mut inside: Vec<ScopeLoss> = lost_inside(losses, scope.prefixes())
        .into_iter()
        .map(|l| ScopeLoss {
            path: l.path().map(str::to_owned),
            reason: l.reason.code().to_owned(),
        })
        .collect();
    inside.sort_by(|a, b| (&a.path, &a.reason).cmp(&(&b.path, &b.reason)));
    let covered = |path: Option<&str>, code: &str| {
        inside
            .iter()
            .any(|l| explains(&l.path, &l.reason, path, code))
    };
    let mut lost_files: Vec<ScopeFile> = lost
        .into_iter()
        .filter(|(path, status, reason)| {
            matches!(*status, "skipped" | "failed") && covered(Some(path), reason)
        })
        .map(|(path, status, reason)| ScopeFile {
            path: path.to_string(),
            status: status.to_string(),
            reason: reason.to_string(),
        })
        .collect();
    lost_files.sort_by(|a, b| a.path.cmp(&b.path));
    let diagnostics = diagnostics
        .into_iter()
        .filter(|d| covered(d.path, d.code))
        .map(|d| ScopeDiagnostic {
            code: d.code.to_string(),
            path: d.path.map(str::to_string),
            message: d.message.to_string(),
        })
        .collect();
    ScopeResult {
        prefixes: scope.prefixes.clone(),
        losses: inside,
        lost_files,
        diagnostics,
    }
}

/// Check a snapshot of one run against a selection.
pub fn check_result(scope: &Scope, snapshot: &AnalysisResult) -> ScopeResult {
    evaluate(
        scope,
        snapshot.lost_input(),
        snapshot
            .lost_files()
            .iter()
            .map(|f| (f.path.as_str(), f.status.as_str(), f.reason.as_str())),
        snapshot.diagnostics().iter().map(|d| Diag {
            code: &d.code,
            path: d.file.as_deref(),
            message: &d.message,
        }),
    )
}

/// Check the published revision that a view reads against a selection.
pub fn check_view(scope: &Scope, view: &View<'_>) -> Result<ScopeResult, ScippyError> {
    let files = view.files(None)?;
    let diagnostics = view.diagnostics()?;
    Ok(evaluate(
        scope,
        &view.lost_input()?,
        files
            .iter()
            .filter(|f| matches!(f.status, FileStatus::Skipped | FileStatus::Failed))
            .map(|f| {
                (
                    f.path.as_str(),
                    f.status.as_str(),
                    f.reason.as_deref().unwrap_or(""),
                )
            }),
        diagnostics.iter().map(|d| Diag {
            code: &d.code,
            path: d.path.as_deref(),
            message: &d.message,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use scippy_core::LossReason;

    use super::*;

    #[test]
    fn a_prefix_matches_whole_segments() {
        let scope = Scope::new(&["1_Projects/", "./notes"]).unwrap();
        let hit = |path: &str| {
            !evaluate(
                &scope,
                &[InputLoss::at_text(path, LossReason::FileTooLarge)],
                [],
                [],
            )
            .complete()
        };
        assert!(hit("1_Projects/a.md"));
        assert!(hit("1_Projects"));
        assert!(hit("notes/x/y.md"));
        assert!(!hit("1_Projects2/a.md"));
        assert!(!hit("other/1_Projects/a.md"));
    }

    #[test]
    fn a_dot_selects_the_whole_project() {
        for whole in [".", "./", ""] {
            assert!(
                Scope::new(&[whole]).unwrap().selects_whole_project(),
                "{whole}"
            );
        }
        assert!(Scope::new(&["a", "."]).unwrap().selects_whole_project());
        assert!(!Scope::new(&["a"]).unwrap().selects_whole_project());
    }

    #[test]
    fn a_bad_prefix_is_refused() {
        assert!(Scope::new::<&str>(&[]).is_err());
        assert!(Scope::new(&["/abs"]).is_err());
        assert!(Scope::new(&["a/../b"]).is_err());
        assert!(Scope::new(&["a//b"]).is_err());
        let whole = Scope::new(&["."]).unwrap();
        assert!(
            !evaluate(
                &whole,
                &[InputLoss::at_text("any/path", LossReason::FileTooLarge)],
                [],
                []
            )
            .complete()
        );
    }

    #[test]
    fn a_run_loss_applies_to_every_selection() {
        let scope = Scope::new(&["a"]).unwrap();
        let result = evaluate(
            &scope,
            &[
                InputLoss::run(LossReason::NonUtf8Path),
                InputLoss::at_text("b/pyproject.toml", LossReason::ManifestError),
                InputLoss::at_text("a/pyproject.toml", LossReason::ManifestError),
                InputLoss::at_text("b/x.py", LossReason::FileTooLarge),
            ],
            [("b/x.py", "skipped", "file-too-large")],
            [
                Diag {
                    code: "non-utf8-path",
                    path: None,
                    message: "m",
                },
                Diag {
                    code: "manifest-error",
                    path: Some("a/pyproject.toml"),
                    message: "m",
                },
            ],
        );
        // The file outside the selection stays out. The two diagnostics explain two losses.
        assert!(result.lost_files.is_empty());
        assert_eq!(result.diagnostics.len(), 2);
        assert_eq!(result.losses.len(), 2);
        assert_eq!(result.pathless(), 1);
        assert!(!result.complete());
    }

    #[test]
    fn a_pathless_diagnostic_does_not_explain_a_loss_at_a_path() {
        // Two folders each lose a name that is not UTF-8. The diagnostics carry no path, so
        // the output cannot say which diagnostic belongs to which folder.
        let losses = [
            InputLoss::at_text("a", LossReason::NonUtf8Path),
            InputLoss::at_text("c", LossReason::NonUtf8Path),
        ];
        let pathless = || Diag {
            code: "non-utf8-path",
            path: None,
            message: "m",
        };
        let scope = Scope::new(&["a"]).unwrap();
        let result = evaluate(&scope, &losses, [], [pathless(), pathless()]);
        // The decision does not change: the loss at `a` refuses the selection `a`.
        assert!(!result.complete());
        assert_eq!(result.losses.len(), 1);
        // The output lists no pathless diagnostic, and it names the loss with its real path.
        assert!(result.diagnostics.is_empty());
        assert_eq!(result.lines(), ["lost input at a (non-utf8-path)"]);
        // The selection `b` has no loss: it passes, and it lists nothing.
        let other = Scope::new(&["b"]).unwrap();
        let result = evaluate(&other, &losses, [], [pathless()]);
        assert!(result.complete());
        assert!(result.diagnostics.is_empty());
    }

    #[test]
    fn a_selection_inside_a_lost_root_overlaps_it() {
        let loss = [InputLoss::at_text("repo", LossReason::RootUnavailable)];
        for inside in ["repo", "repo/src", "repo/src/a.py"] {
            let scope = Scope::new(&[inside]).unwrap();
            assert!(!evaluate(&scope, &loss, [], []).complete(), "{inside}");
        }
        for outside in ["repo2", "other"] {
            let scope = Scope::new(&[outside]).unwrap();
            assert!(evaluate(&scope, &loss, [], []).complete(), "{outside}");
        }
    }
}
