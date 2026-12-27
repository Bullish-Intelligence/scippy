//! The records that a snapshot holds: outcomes, outlines, inputs, and diagnostics.

use std::fs::Metadata;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::candidates::Candidates;
use crate::diagnostic::{Severity, Stage};

/// What an [`OutlineRecord`] describes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutlineKind {
    /// The document itself.
    #[default]
    Document,
    /// A section of a document, with a level and a text.
    Section,
    /// A block of a document, with an id.
    Block,
}

/// The facts of a pack-defined entity that find it again after an edit, a move, or a rename.
///
/// A pack of the notes identity family gives one record to each document, section, and block
/// that has an entity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineRecord {
    /// What the record describes.
    pub kind: OutlineKind,
    /// The stable id that the author wrote for a document, when the document has a valid one.
    pub external_id: Option<String>,
    /// The level of a section, from 1 to 6.
    pub level: Option<u8>,
    /// The texts of the enclosing sections of a section, from the outermost to the innermost.
    pub ancestors: Vec<String>,
    /// The text of a section, without its marks and without a `~N` suffix.
    pub text: Option<String>,
    /// The place of a section among the sections with the same text and the same ancestors,
    /// counted from 0.
    pub ordinal: Option<u32>,
    /// The digest of the body of a section, as 32 lowercase hex digits. The body runs from
    /// the line after the section head to the next section of the same or a higher level. The
    /// digest reads the text with white space normalized. It does not read the text of the head.
    pub section_digest: Option<String>,
    /// The number of words in the body of the section.
    pub section_tokens: Option<u32>,
    /// The id of a block, without its caret.
    pub block_id: Option<String>,
}

/// A diagnostic with its machine-readable code and source range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisDiagnostic {
    pub severity: Severity,
    pub stage: Stage,
    pub file: Option<String>,
    pub range: Option<(u32, u32)>,
    pub code: String,
    pub message: String,
}

/// Why an ambiguous reference has several candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AmbiguityKind {
    /// The analysis found several targets and cannot choose.
    Competing,
    /// The language supports all targets at once, for example a union type.
    Union,
}

impl AmbiguityKind {
    /// The stable text form: `competing` or `union`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Competing => "competing",
            Self::Union => "union",
        }
    }

    /// The kind with this stable text, or `None` for an unknown text.
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "competing" => Some(Self::Competing),
            "union" => Some(Self::Union),
            _ => None,
        }
    }
}

/// The one outcome of a reference search. `T` names a target: a typed id in a
/// [`Snapshot`](crate::Snapshot).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome<T> {
    /// One target.
    Resolved { target: T },
    /// Several candidates, in a fixed order.
    Ambiguous {
        candidates: Candidates<T>,
        kind: AmbiguityKind,
        /// The choice between the candidates needs the order of a class that has none, so the
        /// kind is `Competing` and the analysis is not exact.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unordered: bool,
    },
    /// No target, with the reason code.
    Unresolved { reason: String },
}

impl<T> Outcome<T> {
    /// One target.
    pub fn resolved(target: T) -> Self {
        Self::Resolved { target }
    }

    /// The target of a resolved reference.
    pub fn target(&self) -> Option<&T> {
        match self {
            Self::Resolved { target } => Some(target),
            _ => None,
        }
    }

    /// The candidates of an ambiguous reference. Any other outcome has none.
    pub fn candidates(&self) -> &[T] {
        match self {
            Self::Ambiguous { candidates, .. } => candidates,
            _ => &[],
        }
    }

    /// The stable text of the outcome, without its data.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Resolved { .. } => "resolved",
            Self::Ambiguous { .. } => "ambiguous",
            Self::Unresolved { .. } => "unresolved",
        }
    }

    /// True when the choice between the candidates needs the order of a class that has none.
    pub fn is_unordered(&self) -> bool {
        matches!(
            self,
            Self::Ambiguous {
                unordered: true,
                ..
            }
        )
    }

    /// The same outcome with other targets.
    pub fn map<'a, U>(&'a self, mut to: impl FnMut(&'a T) -> U) -> Outcome<U> {
        match self {
            Self::Resolved { target } => Outcome::Resolved { target: to(target) },
            Self::Ambiguous {
                candidates,
                kind,
                unordered,
            } => Outcome::Ambiguous {
                candidates: candidates.map(to),
                kind: *kind,
                unordered: *unordered,
            },
            Self::Unresolved { reason } => Outcome::Unresolved {
                reason: reason.clone(),
            },
        }
    }
}

/// A support file that the run read: a manifest, or a configuration file that a pack names.
/// The file shapes the facts, and no document holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisInput {
    /// The path below the project root.
    pub path: String,
    /// The SHA-256 of the bytes at the start of the run. `None` when the file did not exist.
    pub sha256: Option<String>,
}

/// A path whose existence shapes the facts, such as an image that a link names. No document
/// holds it, and the run does not read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathProbe {
    /// The path below the project root.
    pub path: String,
    /// A file or a folder stood there during the run.
    pub exists: bool,
}

impl PathProbe {
    /// The entry at `path` below `root`. It follows no symbolic link, so it never leaves the
    /// root: the entry of a link is the link, and a path through a link has no entry. `path` has
    /// no `.` and no `..`.
    pub fn entry(root: &Path, path: &str) -> Option<Metadata> {
        let mut at = root.to_path_buf();
        let mut found: Option<Metadata> = None;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            if found.as_ref().is_some_and(Metadata::is_symlink) {
                return None;
            }
            at.push(part);
            found = Some(std::fs::symlink_metadata(&at).ok()?);
        }
        found
    }
}

/// The kind of identity that the entities of a pack have.
///
/// The identity store reads this value and nothing else to choose the rules that bind an entity
/// again after an edit, a move, or a rename.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdentityFamily {
    /// Declarations in source code. The identity follows the symbol and the digests.
    #[default]
    Code,
    /// Documents with sections and blocks. The identity follows the external id or the path.
    Notes,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ambiguous_outcome_with_one_candidate_does_not_read() {
        let two: Outcome<String> = Outcome::Ambiguous {
            candidates: Candidates::new(vec!["a".into(), "b".into()]).unwrap(),
            kind: AmbiguityKind::Union,
            unordered: false,
        };
        let json = serde_json::to_string(&two).unwrap();
        assert!(json.contains(r#""kind":"union""#), "{json}");
        for bad in [r#""candidates":[]"#, r#""candidates":["a"]"#] {
            let bad = json.replace(r#""candidates":["a","b"]"#, bad);
            assert!(
                serde_json::from_str::<Outcome<String>>(&bad).is_err(),
                "{bad}"
            );
        }
        assert_eq!(serde_json::from_str::<Outcome<String>>(&json).unwrap(), two);
    }
}
