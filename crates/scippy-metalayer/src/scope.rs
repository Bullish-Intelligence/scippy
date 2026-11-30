//! Strict by selection: which lost input lies inside a selection of paths.
//!
//! `input_complete` stays one bit for the whole run. A reader that needs only some paths asks a
//! narrower question: did the run lose input that its selection needs? The answer has two parts.
//!
//! - A lost file (status `skipped` or `failed`) lies inside the selection when its path does.
//! - A diagnostic that makes the run incomplete applies to the selection when its path lies
//!   inside it. These are the diagnostics with the severity `error` and the codes in
//!   `INCOMPLETE_CODES`.
//!
//! A diagnostic that has no path cannot be placed. It applies to every selection, so the check
//! refuses. A silent pass would hide a loss that might lie inside the selection.
//!
//! A selection is a list of path prefixes. A prefix matches whole path segments: `1_Projects`
//! matches `1_Projects/a.md` and does not match `1_Projects2/a.md`.

use scippy_core::{AnalysisSnapshot, INCOMPLETE_CODES, ScippyError};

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

    /// Say whether a project-relative path lies inside the selection.
    pub fn contains(&self, path: &str) -> bool {
        self.prefixes.iter().any(|p| {
            p.is_empty()
                || path == p
                || path
                    .strip_prefix(p.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }
}

/// A lost file inside the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeFile {
    pub path: String,
    pub status: String,
    pub reason: String,
}

/// A diagnostic that makes the run incomplete and applies to the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeDiagnostic {
    pub code: String,
    /// `None` when the diagnostic has no path. It then applies to every selection.
    pub path: Option<String>,
    pub message: String,
}

/// The result of the check for one selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeResult {
    pub prefixes: Vec<String>,
    pub lost_files: Vec<ScopeFile>,
    pub diagnostics: Vec<ScopeDiagnostic>,
}

impl ScopeResult {
    /// True when the run lost nothing that the selection needs.
    pub fn complete(&self) -> bool {
        self.lost_files.is_empty() && self.diagnostics.is_empty()
    }

    /// The count of diagnostics that have no path.
    pub fn pathless(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.path.is_none()).count()
    }

    /// The lines of a refusal. Each lost file and each diagnostic has one line.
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
        out
    }

    /// The JSON value of the result, for `--json`.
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
        })
    }
}

/// One diagnostic as the check reads it.
struct Diag<'a> {
    severity: &'a str,
    code: &'a str,
    path: Option<&'a str>,
    message: &'a str,
}

fn evaluate<'a>(
    scope: &Scope,
    lost: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    diagnostics: impl IntoIterator<Item = Diag<'a>>,
) -> ScopeResult {
    let mut lost_files: Vec<ScopeFile> = lost
        .into_iter()
        .filter(|(path, status, _)| matches!(*status, "skipped" | "failed") && scope.contains(path))
        .map(|(path, status, reason)| ScopeFile {
            path: path.to_string(),
            status: status.to_string(),
            reason: reason.to_string(),
        })
        .collect();
    lost_files.sort_by(|a, b| a.path.cmp(&b.path));
    let diagnostics = diagnostics
        .into_iter()
        .filter(|d| d.severity.eq_ignore_ascii_case("error") || INCOMPLETE_CODES.contains(&d.code))
        .filter(|d| d.path.is_none_or(|p| scope.contains(p)))
        .map(|d| ScopeDiagnostic {
            code: d.code.to_string(),
            path: d.path.map(str::to_string),
            message: d.message.to_string(),
        })
        .collect();
    ScopeResult {
        prefixes: scope.prefixes.clone(),
        lost_files,
        diagnostics,
    }
}

/// Check a snapshot of one run against a selection.
pub fn check_snapshot(scope: &Scope, snapshot: &AnalysisSnapshot) -> ScopeResult {
    evaluate(
        scope,
        snapshot
            .lost_files
            .iter()
            .map(|f| (f.path.as_str(), f.status.as_str(), f.reason.as_str())),
        snapshot.diagnostics.iter().map(|d| Diag {
            severity: &d.severity,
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
            severity: &d.severity,
            code: &d.code,
            path: d.path.as_deref(),
            message: &d.message,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_matches_whole_segments() {
        let scope = Scope::new(&["1_Projects/", "./notes"]).unwrap();
        assert!(scope.contains("1_Projects/a.md"));
        assert!(scope.contains("1_Projects"));
        assert!(scope.contains("notes/x/y.md"));
        assert!(!scope.contains("1_Projects2/a.md"));
        assert!(!scope.contains("other/1_Projects/a.md"));
    }

    #[test]
    fn a_bad_prefix_is_refused() {
        assert!(Scope::new::<&str>(&[]).is_err());
        assert!(Scope::new(&["/abs"]).is_err());
        assert!(Scope::new(&["a/../b"]).is_err());
        assert!(Scope::new(&["a//b"]).is_err());
        assert!(Scope::new(&["."]).unwrap().contains("any/path"));
    }

    #[test]
    fn a_pathless_diagnostic_applies_to_every_selection() {
        let scope = Scope::new(&["a"]).unwrap();
        let diag = |code, path| Diag {
            severity: "warning",
            code,
            path,
            message: "m",
        };
        let result = evaluate(
            &scope,
            [("b/x.py", "skipped", "file-too-large")],
            [
                diag("non-utf8-path", None),
                diag("manifest-error", Some("b/pyproject.toml")),
                diag("manifest-error", Some("a/pyproject.toml")),
                diag("root-overlap", None),
            ],
        );
        assert!(result.lost_files.is_empty());
        assert_eq!(result.diagnostics.len(), 2);
        assert_eq!(result.pathless(), 1);
        assert!(!result.complete());
    }
}
