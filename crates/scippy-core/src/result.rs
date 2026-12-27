//! The result of a run: the facts, and what the run says about itself.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use scippy_model::{LineIndex, Outcome, Snapshot, Target};
use scippy_scip::Texts;

use crate::error::ScippyError;
use crate::report::IndexReport;

/// The facts and the report of one completed analysis run.
pub struct AnalysisResult {
    snapshot: Snapshot,
    /// The canonical root of the project.
    root: PathBuf,
    /// The text of each indexed file, as the run read it once.
    texts: Texts,
    report: IndexReport,
    /// The trace file that the request names.
    trace: Option<PathBuf>,
    /// The SCIP index, made on first use.
    scip: OnceLock<Vec<u8>>,
}

impl AnalysisResult {
    pub(crate) fn new(
        snapshot: Snapshot,
        root: PathBuf,
        texts: Texts,
        report: IndexReport,
        trace: Option<PathBuf>,
    ) -> Self {
        Self {
            snapshot,
            root,
            texts,
            report,
            trace,
            scip: OnceLock::new(),
        }
    }

    /// The canonical fact set. Every projection reads this value.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// The counters and the diagnostics of the run.
    pub fn report(&self) -> &IndexReport {
        &self.report
    }

    /// The SCIP index of the result. The first call encodes it, and each later call returns the
    /// same bytes, so the publisher and the file writer share one encoding. Check the strictness
    /// first.
    pub fn scip_bytes(&self) -> Result<&[u8], ScippyError> {
        if let Some(bytes) = self.scip.get() {
            return Ok(bytes);
        }
        #[cfg(any(test, feature = "test-support"))]
        support::count_encode(&self.root);
        let bytes = scippy_scip::encode(&self.root, &self.snapshot, &self.texts)?;
        Ok(self.scip.get_or_init(|| bytes))
    }

    /// Write the trace file of the request, one sorted line for each reference: the place, the
    /// outcome, and the targets or the reason. It does nothing when the request names no trace
    /// file.
    ///
    /// A trace file is output. A caller that checks strictness calls this after the check
    /// passes, so a refused run does not create or overwrite the file.
    pub fn write_trace(&self) -> Result<(), ScippyError> {
        let Some(path) = &self.trace else {
            return Ok(());
        };
        let mut lines = self.trace_lines();
        lines.sort();
        lines.push(String::new());
        Ok(scippy_scip::write_atomic(
            path,
            lines.join("\n").as_bytes(),
        )?)
    }

    fn trace_lines(&self) -> Vec<String> {
        let symbol = |target: &Target| match target {
            Target::Entity(id) => self.snapshot.entities[id.0 as usize].symbol.as_str(),
            Target::Outside(id) => self.snapshot.outside[id.0 as usize].key.as_str(),
        };
        let mut out = Vec::new();
        for file in self
            .snapshot
            .files
            .iter()
            .filter(|f| !f.references.is_empty())
        {
            let lines = LineIndex::new(self.texts.get(&file.path).map_or("", |text| text));
            for reference in &file.references {
                let at = match lines.point(reference.span.start) {
                    Ok(at) => format!("{}:{}", at.start_line + 1, at.start_character),
                    Err(_) => format!("byte {}", reference.span.start),
                };
                let detail = match &reference.outcome {
                    Outcome::Resolved { target } => format!("resolved\t{}", symbol(target)),
                    Outcome::Ambiguous {
                        candidates, kind, ..
                    } => {
                        let names: Vec<&str> = candidates.iter().map(symbol).collect();
                        let word = match kind {
                            scippy_model::AmbiguityKind::Union => "union",
                            scippy_model::AmbiguityKind::Competing => "ambiguous",
                        };
                        format!("{word}\t{}", names.join(" | "))
                    }
                    Outcome::Unresolved { reason } => format!("unresolved\t{reason}"),
                };
                out.push(format!("{}:{at}\t{detail}", file.path));
            }
        }
        out
    }
}

/// Write the bytes of a SCIP index to `output` through a temporary file and a rename. A failure
/// leaves no truncated file.
pub fn write_scip(output: &Path, bytes: &[u8]) -> Result<(), ScippyError> {
    Ok(scippy_scip::write_atomic(output, bytes)?)
}

/// Seams for tests. A product build leaves them out.
#[cfg(any(test, feature = "test-support"))]
mod support {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    /// The encoder calls, counted for each project root. A call from any thread counts. A test
    /// reads the count of its own project, so tests that run at once do not disturb each other.
    static ENCODES: Mutex<Option<HashMap<PathBuf, usize>>> = Mutex::new(None);

    pub(super) fn count_encode(root: &Path) {
        let mut encodes = ENCODES.lock().unwrap_or_else(PoisonError::into_inner);
        *encodes
            .get_or_insert_with(HashMap::new)
            .entry(root.to_path_buf())
            .or_default() += 1;
    }

    /// The number of SCIP encoder calls for the project at `root`, from any thread.
    pub fn encode_calls(root: &Path) -> usize {
        // A result holds the canonical root. Fall back to the path as given for a root that does
        // not exist.
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let encodes = ENCODES.lock().unwrap_or_else(PoisonError::into_inner);
        encodes
            .as_ref()
            .and_then(|counts| counts.get(&root))
            .copied()
            .unwrap_or(0)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use support::encode_calls;

#[cfg(test)]
mod tests {
    use scippy_model::{
        FileFacts, FileStatus, ProjectRelativePath, Reference, ReferenceUse, RunInfo, Span,
    };

    use super::*;

    /// A result with one file, `b\na\n`, that has a reference at each letter.
    fn result(root: &str, trace: Option<PathBuf>) -> AnalysisResult {
        let path = ProjectRelativePath::new("x.py").unwrap();
        let reference = |start| Reference {
            span: Span::new(start, start + 1),
            usage: ReferenceUse::Use,
            kind: None,
            outcome: Outcome::Unresolved {
                reason: "no-binding".into(),
            },
        };
        let snapshot = Snapshot {
            run: RunInfo::default(),
            files: vec![FileFacts {
                path: path.clone(),
                status: FileStatus::Indexed,
                pack: None,
                language: None,
                sha256: None,
                size: None,
                stale: false,
                references: vec![reference(2), reference(0)],
                sites: Vec::new(),
            }],
            entities: Vec::new(),
            outside: Vec::new(),
            edges: Vec::new(),
            losses: Vec::new(),
            diagnostics: Vec::new(),
        };
        let texts = Texts::from([(path, "b\na\n".into())]);
        AnalysisResult::new(
            snapshot,
            PathBuf::from(root),
            texts,
            IndexReport::default(),
            trace,
        )
    }

    #[test]
    fn the_index_is_encoded_once_and_the_count_includes_another_thread() {
        let root = "/scippy-encode-count-thread";
        let one = result(root, None);
        assert_eq!(encode_calls(Path::new(root)), 0);
        std::thread::scope(|scope| {
            scope.spawn(|| one.scip_bytes().unwrap());
        });
        one.scip_bytes().unwrap();
        assert_eq!(encode_calls(Path::new(root)), 1);
        // Another project root has its own count.
        assert_eq!(encode_calls(Path::new("/scippy-encode-count-other")), 0);
    }

    #[test]
    fn the_trace_file_is_sorted_and_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let trace = dir.path().join("trace.tsv");
        std::fs::write(&trace, "old\n").unwrap();
        result("/project", Some(trace.clone()))
            .write_trace()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&trace).unwrap(),
            "x.py:1:0\tunresolved\tno-binding\nx.py:2:0\tunresolved\tno-binding\n"
        );
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["trace.tsv"]);
    }

    #[test]
    fn a_trace_that_cannot_be_written_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none/trace.tsv");
        assert!(matches!(
            result("/project", Some(missing)).write_trace(),
            Err(ScippyError::Io { .. })
        ));
        let trace = dir.path().join("trace.tsv");
        std::fs::create_dir(&trace).unwrap();
        std::fs::write(trace.join("keep"), "old").unwrap();
        assert!(
            result("/project", Some(trace.clone()))
                .write_trace()
                .is_err()
        );
        assert_eq!(std::fs::read(trace.join("keep")).unwrap(), b"old");
    }
}
