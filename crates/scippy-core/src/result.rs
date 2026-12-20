//! The one analysis result of a run.
//!
//! [`AnalysisResult`] holds what a run found: the documents, the symbols, the references, the
//! edges, the lost input, and the diagnostics. The SCIP encoder, the facts publisher, the
//! identity rebinder, the strictness check, and the diagnostics all read it.
//!
//! The fields are private. The result computes `input_complete` and `analysis_exact` from its
//! content and never stores them. The run report keeps the counters and the timings. They stay
//! outside the equality of two results and outside the publish key.

use std::borrow::Cow;
use std::fmt;
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::emit::{self, Document, Occurrence, Role, ScipInput, SymbolInfo, SymbolKind};
use crate::error::ScippyError;
use crate::identity::SymbolId;
use crate::language::RootMode;
use crate::loss::{self, InputLoss};
use crate::project::ProjectRelativePath;
use crate::report::IndexReport;
use crate::snapshot::{
    AnalysisDiagnostic, AnalysisDocument, AnalysisEdge, AnalysisFile, AnalysisInput,
    AnalysisOccurrence, AnalysisReference, AnalysisSymbol, Capture, RunContext, lost_input,
    sha256_hex, symbol_info,
};

/// The facts and the diagnostics of one completed analysis run.
#[derive(Clone, Debug)]
pub struct AnalysisResult {
    documents: Vec<AnalysisDocument>,
    /// The accepted files that the run did not index, sorted by path. A file here can still have
    /// a document, as a note that the run could not read has a document with no facts but its
    /// module.
    lost_files: Vec<AnalysisFile>,
    references: Vec<AnalysisReference>,
    /// The inheritance edges, and the links and embeds of native packs, sorted.
    edges: Vec<AnalysisEdge>,
    external_symbols: Vec<AnalysisSymbol>,
    diagnostics: Vec<AnalysisDiagnostic>,
    /// The input that the run lost, sorted. It holds a record for each file with the status
    /// `skipped` or `failed`, a record from each producer that lost input without a file row,
    /// and a `Run` record with the reason `unclassified-error` for each error diagnostic that
    /// no other record explains.
    lost_input: Vec<InputLoss>,
    /// The version of the tool that made the run.
    tool_version: String,
    /// The canonical absolute path of the project root.
    project_root: PathBuf,
    /// The virtual folders of the extra roots, sorted. A links-only run lists them too, but it
    /// resolves no shard.
    shards: Vec<String>,
    /// The settings of the run that change the analysis: the input limits, the resolve limits,
    /// and the package overrides. It is text with a fixed order.
    options: String,
    /// Which roots the run read.
    root_mode: RootMode,
    /// The support files that the run read, sorted by path. Each one is part of the input.
    support_inputs: Vec<AnalysisInput>,
    /// The counters and the timings of the run. They are not part of the result: they stay out
    /// of its equality and out of the publish key.
    report: IndexReport,
    /// The trace file and its lines, when the request names a trace file. The result keeps them
    /// until [`AnalysisResult::write_trace`] writes them. They are not part of the result.
    trace: Option<(PathBuf, Vec<String>)>,
    /// The SCIP encoding of the result, made on first use. It is not part of the result: it is
    /// a function of the other fields. Each change of a field in a test drops it.
    scip: EncodedScip,
}

/// The SCIP bytes of one result. [`AnalysisResult::scip_bytes`] makes them once.
#[derive(Clone, Default)]
struct EncodedScip(OnceLock<Vec<u8>>);

impl fmt::Debug for EncodedScip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.get() {
            Some(bytes) => write!(f, "EncodedScip({} bytes)", bytes.len()),
            None => f.write_str("EncodedScip(not encoded)"),
        }
    }
}

/// Every field of an [`AnalysisResult`] that a publication depends on, with the flags that the
/// result computes.
///
/// [`AnalysisResult::parts`] makes it with a destructuring pattern that has no `..`. A new field
/// of the result stops the build there until `parts` handles the field: it adds the field here
/// or leaves it out on purpose with `field: _`. The publish key destructures this type in the
/// same way, so the key covers the new field too.
#[derive(Debug)]
pub struct AnalysisParts<'a> {
    pub documents: &'a [AnalysisDocument],
    pub lost_files: &'a [AnalysisFile],
    pub references: &'a [AnalysisReference],
    pub edges: &'a [AnalysisEdge],
    pub external_symbols: &'a [AnalysisSymbol],
    pub diagnostics: &'a [AnalysisDiagnostic],
    pub input_complete: bool,
    pub lost_input: &'a [InputLoss],
    pub analysis_exact: bool,
    pub bounded_references: usize,
    pub tool_version: &'a str,
    pub project_root: Cow<'a, str>,
    pub shards: &'a [String],
    pub options: &'a str,
    pub root_mode: RootMode,
    pub support_inputs: &'a [AnalysisInput],
}

impl AnalysisResult {
    pub(crate) fn new(
        documents: &[Document],
        external_symbols: &[SymbolInfo],
        capture: Capture,
        report: IndexReport,
        context: RunContext,
    ) -> Self {
        let mut stages = crate::pipeline::StageLog::new();
        let mark = stages.start();
        let stale: std::collections::HashSet<&str> =
            report.stale_files.iter().map(String::as_str).collect();
        let documents = documents
            .iter()
            .map(|d| {
                // A stub document has no language and no text.
                let stub = d.language.is_empty();
                let file = context.files.get(d.path.as_str());
                AnalysisDocument {
                    path: d.path.as_str().to_owned(),
                    language: d.language.clone(),
                    pack: file.map(|f| f.0.clone()),
                    identity: context
                        .identities
                        .get(d.path.as_str())
                        .copied()
                        .unwrap_or_default(),
                    real_path: file
                        .and_then(|f| f.1.clone())
                        .or_else(|| context.link_targets.get(d.path.as_str()).cloned()),
                    sha256: (!stub).then(|| sha256_hex(d.source.as_bytes())),
                    source: d.source.clone(),
                    stale: stale.contains(d.path.as_str()),
                    occurrences: d
                        .occurrences
                        .iter()
                        .map(|o| AnalysisOccurrence {
                            start: o.start_byte,
                            end: o.end_byte,
                            symbol: o.symbol.as_str().to_owned(),
                            role: o.role.code().to_owned(),
                        })
                        .collect(),
                    symbols: d.symbols.iter().map(symbol_info).collect(),
                    sites: d.sites.clone(),
                }
            })
            .collect();
        stages.add("documents", mark);
        let mark = stages.start();
        let Capture {
            mut references,
            mut edges,
        } = capture;
        references.sort_by(|a, b| (&a.path, a.start, a.end).cmp(&(&b.path, b.start, b.end)));
        edges.sort_by(|a, b| {
            (&a.path, a.span, &a.kind, &a.source).cmp(&(&b.path, b.span, &b.kind, &b.source))
        });
        let lost_files: Vec<AnalysisFile> = report
            .lost_files
            .iter()
            .map(|l| AnalysisFile {
                path: l.path.clone(),
                pack: l.pack.clone(),
                real_path: l.real_path.clone(),
                status: l.reason.file_status().to_owned(),
                reason: l.reason.code().to_owned(),
                sha256: l.sha256.clone(),
            })
            .collect();
        let lost_input = lost_input(&report);
        stages.add("sort_and_flags", mark);
        stages.print("result");
        let diagnostics = report
            .diagnostics
            .iter()
            .map(|d| AnalysisDiagnostic {
                severity: format!("{:?}", d.severity),
                stage: format!("{:?}", d.stage),
                file: d.file.clone(),
                range: d.range,
                code: d.code.to_owned(),
                message: d.message.clone(),
            })
            .collect();
        Self {
            documents,
            lost_files,
            references,
            edges,
            external_symbols: external_symbols.iter().map(symbol_info).collect(),
            diagnostics,
            lost_input,
            tool_version: env!("CARGO_PKG_VERSION").to_owned(),
            project_root: context.project_root,
            shards: context.shards,
            options: context.options,
            root_mode: context.root_mode,
            support_inputs: context.support_inputs,
            report,
            trace: None,
            scip: EncodedScip::default(),
        }
    }

    pub fn documents(&self) -> &[AnalysisDocument] {
        &self.documents
    }

    /// The accepted files that the run did not index, sorted by path.
    pub fn lost_files(&self) -> &[AnalysisFile] {
        &self.lost_files
    }

    pub fn references(&self) -> &[AnalysisReference] {
        &self.references
    }

    /// The inheritance edges, and the links and embeds of native packs, sorted.
    pub fn edges(&self) -> &[AnalysisEdge] {
        &self.edges
    }

    pub fn external_symbols(&self) -> &[AnalysisSymbol] {
        &self.external_symbols
    }

    pub fn diagnostics(&self) -> &[AnalysisDiagnostic] {
        &self.diagnostics
    }

    /// The input that the run lost, sorted.
    pub fn lost_input(&self) -> &[InputLoss] {
        &self.lost_input
    }

    /// False when the run lost input: [`lost_input`](Self::lost_input) has a record. The
    /// function [`input_complete`](crate::input_complete) decides it. A shadowed file does not
    /// change it. A bounded search does not change it: see
    /// [`analysis_exact`](Self::analysis_exact).
    pub fn input_complete(&self) -> bool {
        loss::input_complete(&self.lost_input)
    }

    /// False when a reference search stopped at a limit, or when a reference needs the order of
    /// a class that has none. A reference with the outcome `Bounded` has no target. A resolved
    /// reference with a limit keeps the nearest binding. An unordered reference is ambiguous
    /// with the kind `Competing`. Any other `Competing` reference does not change this. This does
    /// not depend on [`input_complete`](Self::input_complete).
    pub fn analysis_exact(&self) -> bool {
        self.bounded_references() == 0 && !self.references.iter().any(|r| r.is_unordered())
    }

    /// The count of references whose search stopped at a limit. It counts both kinds.
    pub fn bounded_references(&self) -> usize {
        self.references.iter().filter(|r| r.is_inexact()).count()
    }

    pub fn tool_version(&self) -> &str {
        &self.tool_version
    }

    /// The canonical absolute path of the project root. A path that is not UTF-8 shows
    /// replacement characters.
    pub fn project_root(&self) -> Cow<'_, str> {
        self.project_root.to_string_lossy()
    }

    pub fn shards(&self) -> &[String] {
        &self.shards
    }

    pub fn options(&self) -> &str {
        &self.options
    }

    /// Which roots the run read. The revision records it in two columns.
    pub fn root_mode(&self) -> RootMode {
        self.root_mode
    }

    pub fn support_inputs(&self) -> &[AnalysisInput] {
        &self.support_inputs
    }

    pub(crate) fn keep_trace(&mut self, path: Option<PathBuf>, lines: Vec<String>) {
        self.trace = path.map(|path| (path, lines));
    }

    /// Write the trace file of the request, one sorted line for each reference. It does nothing
    /// when the request names no trace file.
    ///
    /// A trace file is output. A caller that checks strictness calls this after the check
    /// passes, so a refused run does not create or overwrite the file.
    pub fn write_trace(&self) -> Result<(), ScippyError> {
        let Some((path, lines)) = &self.trace else {
            return Ok(());
        };
        let mut lines = lines.clone();
        lines.sort();
        let mut text = String::new();
        for line in lines {
            text.push_str(&line);
            text.push('\n');
        }
        // The trace file is output, so it gets the atomic write of the index file.
        crate::emit::write_atomic(path, text.as_bytes())
    }

    /// The counters and the timings of the run. They are not part of the result.
    pub fn report(&self) -> &IndexReport {
        &self.report
    }

    /// Take the report out of the result.
    pub fn into_report(self) -> IndexReport {
        self.report
    }

    /// Every field that a publication depends on. See [`AnalysisParts`].
    pub fn parts(&self) -> AnalysisParts<'_> {
        let Self {
            documents,
            lost_files,
            references,
            edges,
            external_symbols,
            diagnostics,
            lost_input,
            tool_version,
            project_root: _,
            shards,
            options,
            root_mode,
            support_inputs,
            report: _,
            trace: _,
            scip: _,
        } = self;
        AnalysisParts {
            documents,
            lost_files,
            references,
            edges,
            external_symbols,
            diagnostics,
            input_complete: self.input_complete(),
            lost_input,
            analysis_exact: self.analysis_exact(),
            bounded_references: self.bounded_references(),
            tool_version,
            project_root: self.project_root(),
            shards,
            options,
            root_mode: *root_mode,
            support_inputs,
        }
    }

    /// The SCIP index of the result. The first call encodes it, and each later call returns the
    /// same bytes. Check the strictness first. A publication takes its bytes from here only, so
    /// the publisher and the file writer share one encoding, and the bytes always belong to
    /// the result.
    pub fn scip_bytes(&self) -> Result<&[u8], ScippyError> {
        if let Some(bytes) = self.scip.0.get() {
            return Ok(bytes);
        }
        let bytes = self.encode_scip()?;
        Ok(self.scip.0.get_or_init(|| bytes))
    }

    /// Encode the SCIP index of the result again, and return a new copy. A publication calls
    /// [`scip_bytes`](Self::scip_bytes) instead, which encodes once.
    pub fn encode_scip(&self) -> Result<Vec<u8>, ScippyError> {
        #[cfg(any(test, feature = "test-support"))]
        support::count_encode(&self.project_root);
        emit::encode_result(self)
    }

    /// The input of the SCIP encoder.
    pub(crate) fn scip_input(&self) -> Result<ScipInput, ScippyError> {
        let documents = self
            .documents
            .iter()
            .map(document_input)
            .collect::<Result<Vec<_>, _>>()?;
        let external_symbols = self
            .external_symbols
            .iter()
            .map(symbol_input)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ScipInput {
            project_root: self.project_root.clone(),
            documents,
            external_symbols,
        })
    }
}

/// Two results are equal when their content is equal. The report is not content.
impl PartialEq for AnalysisResult {
    fn eq(&self, other: &Self) -> bool {
        // The pattern has no `..`: a new field must join the comparison or leave it on purpose.
        let Self {
            documents,
            lost_files,
            references,
            edges,
            external_symbols,
            diagnostics,
            lost_input,
            tool_version,
            project_root,
            shards,
            options,
            root_mode,
            support_inputs,
            report: _,
            trace: _,
            scip: _,
        } = self;
        *documents == other.documents
            && *lost_files == other.lost_files
            && *references == other.references
            && *edges == other.edges
            && *external_symbols == other.external_symbols
            && *diagnostics == other.diagnostics
            && *lost_input == other.lost_input
            && *tool_version == other.tool_version
            && *project_root == other.project_root
            && *shards == other.shards
            && *options == other.options
            && *root_mode == other.root_mode
            && *support_inputs == other.support_inputs
    }
}

impl Eq for AnalysisResult {}

fn document_input(d: &AnalysisDocument) -> Result<Document, ScippyError> {
    let occurrences = d
        .occurrences
        .iter()
        .map(|o| {
            let role = Role::from_code(&o.role).ok_or_else(|| {
                ScippyError::Serialize(format!(
                    "unknown occurrence role {:?} in {}",
                    o.role, d.path
                ))
            })?;
            Ok(Occurrence {
                start_byte: o.start,
                end_byte: o.end,
                symbol: SymbolId::from_text(&o.symbol),
                role,
            })
        })
        .collect::<Result<Vec<_>, ScippyError>>()?;
    Ok(Document {
        path: ProjectRelativePath::new(&d.path)?,
        language: d.language.clone(),
        source: d.source.clone(),
        occurrences,
        symbols: d
            .symbols
            .iter()
            .map(symbol_input)
            .collect::<Result<_, _>>()?,
        sites: Vec::new(),
    })
}

fn symbol_input(s: &AnalysisSymbol) -> Result<SymbolInfo, ScippyError> {
    let kind = SymbolKind::from_name(&s.kind).ok_or_else(|| {
        ScippyError::Serialize(format!("unknown symbol kind {:?} of {}", s.kind, s.symbol))
    })?;
    Ok(SymbolInfo {
        symbol: SymbolId::from_text(&s.symbol),
        kind,
        display_name: s.display_name.clone(),
        implements: s
            .implements
            .iter()
            .map(|t| SymbolId::from_text(t))
            .collect(),
        references: s
            .references
            .iter()
            .map(|t| SymbolId::from_text(t))
            .collect(),
        decl: s.decl.clone(),
    })
}

/// Seams for tests. A product build leaves them out.
#[cfg(any(test, feature = "test-support"))]
mod support {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;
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

    impl AnalysisResult {
        /// An empty result with fixed run metadata, for the tests of other crates.
        pub fn synthetic() -> Self {
            Self {
                documents: Vec::new(),
                lost_files: Vec::new(),
                references: Vec::new(),
                edges: Vec::new(),
                external_symbols: Vec::new(),
                diagnostics: Vec::new(),
                lost_input: Vec::new(),
                tool_version: "test".into(),
                project_root: PathBuf::from("/project"),
                shards: Vec::new(),
                options: "options".into(),
                root_mode: RootMode::All,
                support_inputs: Vec::new(),
                report: IndexReport::default(),
                trace: None,
                scip: EncodedScip::default(),
            }
        }

        /// Fix the SCIP bytes of the result. A synthetic result has a thin encoding, and a test
        /// that checks the publish key needs bytes that it controls. A later change of a field
        /// drops the bytes again.
        pub fn set_scip(&mut self, bytes: &[u8]) {
            self.scip = EncodedScip(OnceLock::from(bytes.to_vec()));
        }

        pub fn documents_mut(&mut self) -> &mut Vec<AnalysisDocument> {
            self.scip = EncodedScip::default();
            &mut self.documents
        }
        pub fn lost_files_mut(&mut self) -> &mut Vec<AnalysisFile> {
            self.scip = EncodedScip::default();
            &mut self.lost_files
        }
        pub fn references_mut(&mut self) -> &mut Vec<AnalysisReference> {
            self.scip = EncodedScip::default();
            &mut self.references
        }
        pub fn edges_mut(&mut self) -> &mut Vec<AnalysisEdge> {
            self.scip = EncodedScip::default();
            &mut self.edges
        }
        pub fn external_symbols_mut(&mut self) -> &mut Vec<AnalysisSymbol> {
            self.scip = EncodedScip::default();
            &mut self.external_symbols
        }
        pub fn diagnostics_mut(&mut self) -> &mut Vec<AnalysisDiagnostic> {
            self.scip = EncodedScip::default();
            &mut self.diagnostics
        }
        pub fn lost_input_mut(&mut self) -> &mut Vec<InputLoss> {
            self.scip = EncodedScip::default();
            &mut self.lost_input
        }
        pub fn shards_mut(&mut self) -> &mut Vec<String> {
            self.scip = EncodedScip::default();
            &mut self.shards
        }
        pub fn options_mut(&mut self) -> &mut String {
            self.scip = EncodedScip::default();
            &mut self.options
        }
        pub fn support_inputs_mut(&mut self) -> &mut Vec<AnalysisInput> {
            self.scip = EncodedScip::default();
            &mut self.support_inputs
        }
        pub fn set_project_root(&mut self, root: &str) {
            self.scip = EncodedScip::default();
            self.project_root = PathBuf::from(root);
        }
        pub fn set_tool_version(&mut self, version: &str) {
            self.scip = EncodedScip::default();
            self.tool_version = version.to_owned();
        }
        pub fn set_root_mode(&mut self, mode: RootMode) {
            self.scip = EncodedScip::default();
            self.root_mode = mode;
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use support::encode_calls;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn the_encode_count_includes_a_call_on_another_thread() {
        let root = "/scippy-encode-count-thread";
        let mut result = AnalysisResult::synthetic();
        result.set_project_root(root);
        assert_eq!(encode_calls(Path::new(root)), 0);
        std::thread::scope(|scope| {
            scope.spawn(|| result.encode_scip().unwrap());
        });
        assert_eq!(encode_calls(Path::new(root)), 1);
        result.encode_scip().unwrap();
        assert_eq!(encode_calls(Path::new(root)), 2);
        // Another project root has its own count.
        assert_eq!(encode_calls(Path::new("/scippy-encode-count-other")), 0);
    }

    fn with_trace(path: &Path) -> AnalysisResult {
        let mut result = AnalysisResult::synthetic();
        result.keep_trace(Some(path.to_path_buf()), vec!["b".into(), "a".into()]);
        result
    }

    #[test]
    fn the_trace_file_is_replaced_whole_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let trace = dir.path().join("trace.tsv");
        std::fs::write(&trace, "old\n").unwrap();
        with_trace(&trace).write_trace().unwrap();
        assert_eq!(std::fs::read_to_string(&trace).unwrap(), "a\nb\n");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["trace.tsv"]);
    }

    #[test]
    fn a_trace_that_cannot_be_written_names_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let Err(ScippyError::Io { path, .. }) =
            with_trace(&dir.path().join("none/trace.tsv")).write_trace()
        else {
            panic!("a missing folder must fail");
        };
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(".scippy-tmp-"), "{name}");
        // A failed write keeps the old trace file.
        let trace = dir.path().join("trace.tsv");
        std::fs::create_dir(&trace).unwrap();
        std::fs::write(trace.join("keep"), "old").unwrap();
        assert!(with_trace(&trace).write_trace().is_err());
        assert_eq!(std::fs::read(trace.join("keep")).unwrap(), b"old");
    }
}
