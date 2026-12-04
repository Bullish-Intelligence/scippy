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

use scippy_core::{AnalysisSnapshot, InputLoss, ScippyError, lost_inside};

use crate::View;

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
}

/// A loss that overlaps the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeLoss {
    /// `None` for a loss of the whole run. It overlaps every selection.
    pub path: Option<String>,
    pub reason: String,
}

/// The result of the check for one selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeResult {
    pub prefixes: Vec<String>,
    pub losses: Vec<ScopeLoss>,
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

    /// The lines of a refusal. Each loss has one line.
    pub fn lines(&self) -> Vec<String> {
        self.losses
            .iter()
            .map(|l| match &l.path {
                Some(path) => format!("lost input at {path} ({})", l.reason),
                None => format!(
                    "lost input with no path (it applies to every selection) ({})",
                    l.reason
                ),
            })
            .collect()
    }

    /// The JSON value of the result, for `--json`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "prefixes": self.prefixes,
            "complete": self.complete(),
            "losses": self.losses.iter().map(|l| serde_json::json!({
                "path": l.path, "reason": l.reason,
            })).collect::<Vec<_>>(),
        })
    }
}

/// Ask the one completeness function of the core which losses overlap the selection.
fn evaluate(scope: &Scope, losses: &[InputLoss]) -> ScopeResult {
    let mut inside: Vec<ScopeLoss> = lost_inside(losses, scope.prefixes())
        .into_iter()
        .map(|l| ScopeLoss {
            path: l.path().map(str::to_owned),
            reason: l.reason.clone(),
        })
        .collect();
    inside.sort_by(|a, b| (&a.path, &a.reason).cmp(&(&b.path, &b.reason)));
    ScopeResult {
        prefixes: scope.prefixes.clone(),
        losses: inside,
    }
}

/// Check a snapshot of one run against a selection.
pub fn check_snapshot(scope: &Scope, snapshot: &AnalysisSnapshot) -> ScopeResult {
    evaluate(scope, &snapshot.lost_input)
}

/// Check the published revision that a view reads against a selection.
pub fn check_view(scope: &Scope, view: &View<'_>) -> Result<ScopeResult, ScippyError> {
    Ok(evaluate(scope, &view.lost_input()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_matches_whole_segments() {
        let scope = Scope::new(&["1_Projects/", "./notes"]).unwrap();
        let hit = |path: &str| !evaluate(&scope, &[InputLoss::at_text(path, "x")]).complete();
        assert!(hit("1_Projects/a.md"));
        assert!(hit("1_Projects"));
        assert!(hit("notes/x/y.md"));
        assert!(!hit("1_Projects2/a.md"));
        assert!(!hit("other/1_Projects/a.md"));
    }

    #[test]
    fn a_bad_prefix_is_refused() {
        assert!(Scope::new::<&str>(&[]).is_err());
        assert!(Scope::new(&["/abs"]).is_err());
        assert!(Scope::new(&["a/../b"]).is_err());
        assert!(Scope::new(&["a//b"]).is_err());
        let whole = Scope::new(&["."]).unwrap();
        assert!(!evaluate(&whole, &[InputLoss::at_text("any/path", "x")]).complete());
    }

    #[test]
    fn a_run_loss_applies_to_every_selection() {
        let scope = Scope::new(&["a"]).unwrap();
        let result = evaluate(
            &scope,
            &[
                InputLoss::run("non-utf8-path"),
                InputLoss::at_text("b/pyproject.toml", "manifest-error"),
                InputLoss::at_text("a/pyproject.toml", "manifest-error"),
                InputLoss::at_text("b/x.py", "file-too-large"),
            ],
        );
        assert_eq!(result.losses.len(), 2);
        assert_eq!(result.pathless(), 1);
        assert!(!result.complete());
    }

    #[test]
    fn a_selection_inside_a_lost_root_overlaps_it() {
        let loss = [InputLoss::at_text("repo", "root-unavailable")];
        for inside in ["repo", "repo/src", "repo/src/a.py"] {
            let scope = Scope::new(&[inside]).unwrap();
            assert!(!evaluate(&scope, &loss).complete(), "{inside}");
        }
        for outside in ["repo2", "other"] {
            let scope = Scope::new(&[outside]).unwrap();
            assert!(evaluate(&scope, &loss).complete(), "{outside}");
        }
    }
}
