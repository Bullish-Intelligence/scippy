//! The outcome counts of an indexing run.

use std::collections::BTreeMap;
use std::fmt;

use scippy_model::{
    AmbiguityKind, Diagnostic, FileStatus, LossReason, LostFile, Outcome, ReferenceUse, Snapshot,
    Target,
};

/// Counts and diagnostics from one indexing run.
///
/// The reference counts are per place in a document. References at one place merge.
#[derive(Clone, Debug, Default)]
pub struct IndexReport {
    pub files_discovered: usize,
    /// Files that became documents.
    pub files_indexed: usize,
    /// Files that the run read or tried to read, and then skipped.
    pub files_skipped: usize,
    /// Files that another file shadows, so that no import reaches them. They are legal, and do
    /// not count as skipped.
    pub files_shadowed: usize,
    /// Files that a pack accepts and the walker skipped before it read them: a symbolic link,
    /// a file over the size limit, a bad file name, or a file after the total limit.
    pub discovery_skipped: usize,
    pub declarations: usize,
    /// The definitions, and the uses of each target.
    pub occurrences: usize,
    pub references_resolved: usize,
    /// Resolved references whose target lies outside the project, such as a builtin.
    /// The count is a part of `references_resolved`.
    pub references_external: usize,
    pub references_unresolved: usize,
    pub references_ambiguous: usize,
    /// Ambiguous references whose candidates are members of distinct classes: a union.
    /// The index has one occurrence for each candidate. The count is a part of
    /// `references_ambiguous`.
    pub references_union: usize,
    /// Why the unresolved references have no target, by stable reason code.
    pub unresolved_reasons: BTreeMap<String, usize>,
    pub diagnostics: Vec<Diagnostic>,
    /// Every accepted file that the run did not index, with its reason. A file skipped at
    /// discovery is here too.
    pub lost_files: Vec<LostFile>,
    /// The indexed files whose content on disk differs, at the end of the run, from the content
    /// that the run read once and indexed. The facts of such a file stay. Sorted by path.
    pub stale_files: Vec<String>,
}

impl IndexReport {
    /// Record a file that the run accepted and did not index. The caller counts it.
    pub(crate) fn lose_file(&mut self, path: &str, pack: &str, reason: LossReason) {
        self.lost_files.push(LostFile {
            path: path.to_owned(),
            pack: Some(pack.to_owned()),
            reason,
        });
    }

    /// Count the facts.
    pub(crate) fn count(&mut self, snapshot: &Snapshot) {
        for file in &snapshot.files {
            self.files_indexed += usize::from(file.status == FileStatus::Indexed);
            self.declarations += file.sites.len();
            self.occurrences += file.sites.len();
            for reference in &file.references {
                let uses = match &reference.outcome {
                    Outcome::Resolved { target } => {
                        self.references_resolved += 1;
                        self.references_external +=
                            usize::from(matches!(target, Target::Outside(_)));
                        1
                    }
                    Outcome::Ambiguous {
                        candidates, kind, ..
                    } => {
                        self.references_ambiguous += 1;
                        if *kind == AmbiguityKind::Union {
                            self.references_union += 1;
                            candidates.len()
                        } else {
                            0
                        }
                    }
                    Outcome::Unresolved { reason } => {
                        self.references_unresolved += 1;
                        *self.unresolved_reasons.entry(reason.clone()).or_default() += 1;
                        0
                    }
                };
                // The site counts already where a reference stands at its own declaration.
                if reference.usage != ReferenceUse::Definition && !reference.span.is_empty() {
                    self.occurrences += uses;
                }
            }
        }
    }
}

impl fmt::Display for IndexReport {
    /// The text summary of the run. It ends with no new line. It holds no diagnostics: print
    /// each [`Diagnostic`] on its own.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "files discovered: {}", self.files_discovered)?;
        writeln!(f, "files indexed: {}", self.files_indexed)?;
        writeln!(f, "files skipped: {}", self.files_skipped)?;
        writeln!(f, "files shadowed: {}", self.files_shadowed)?;
        writeln!(f, "declarations: {}", self.declarations)?;
        writeln!(f, "occurrences: {}", self.occurrences)?;
        writeln!(f, "references resolved: {}", self.references_resolved)?;
        writeln!(f, "references external: {}", self.references_external)?;
        writeln!(f, "references unresolved: {}", self.references_unresolved)?;
        writeln!(f, "references ambiguous: {}", self.references_ambiguous)?;
        write!(f, "references union: {}", self.references_union)?;
        for (reason, n) in &self.unresolved_reasons {
            write!(f, "\nunresolved {reason}: {n}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_prints_the_summary_lines() {
        let mut report = IndexReport {
            files_discovered: 3,
            ..IndexReport::default()
        };
        report.unresolved_reasons.insert("no-binding".into(), 4);
        let text = report.to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "files discovered: 3");
        assert_eq!(lines[10], "references union: 0");
        assert_eq!(lines[11], "unresolved no-binding: 4");
        assert!(!text.ends_with('\n'));
    }
}
