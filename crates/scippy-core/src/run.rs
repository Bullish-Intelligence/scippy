//! One run: prepare the packs, walk the project, analyze each pack, and gather the facts.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use scippy_engine::Native;
use scippy_model::{
    AnalysisDiagnostic, AnalysisInput, Diagnostic, FileFacts, FileIx, FileStatus, InputLoss,
    InputProblem, LossReason, ProjectRelativePath, RunInfo, Severity, Snapshot, Stage, sha256_hex,
};

use crate::error::ScippyError;
use crate::facts::Facts;
use crate::language::{LanguagePack, Manifest, PackInput, PackOutput, PreparedPack, SourceText};
use crate::project::{
    self, Discovery, FoundFile, InputLimits, LimitOverrides, ProjectFile, Router,
};
use crate::report::IndexReport;
use crate::result::AnalysisResult;
use crate::settings::Settings;
use crate::source::{ReadHook, SourceStore};
use crate::stagelog::StageLog;

/// What to index and where to write the result.
#[derive(Clone, Debug)]
pub struct IndexRequest {
    pub root: PathBuf,
    pub output: PathBuf,
    /// The database files that the run writes after the analysis.
    pub databases: Vec<PathBuf>,
    pub limits: InputLimits,
    /// Take the input limits from the packs. When this is set, each pack has the limits that it
    /// suggests, with these overrides on top. The field `limits` then does not apply.
    pub limit_overrides: Option<LimitOverrides>,
    /// Replace the package name that the language pack chooses.
    pub package_name: Option<String>,
    /// Replace the package version that the language pack chooses.
    pub package_version: Option<String>,
    /// Write one line for each reference location to this file. It is a debugging report.
    /// The file is not part of the index.
    pub trace: Option<PathBuf>,
    /// A test hook. The run calls it after it reads a project source file. See [`ReadHook`].
    #[doc(hidden)]
    pub read_hook: Option<ReadHook>,
}

impl IndexRequest {
    pub fn new(root: impl Into<PathBuf>, output: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            output: output.into(),
            databases: Vec::new(),
            limits: InputLimits::default(),
            limit_overrides: None,
            package_name: None,
            package_version: None,
            trace: None,
            read_hook: None,
        }
    }
}

/// A pack that is ready for the project.
struct ReadyPack<'a> {
    pack: &'a dyn LanguagePack,
    prepared: Box<dyn PreparedPack>,
    limits: InputLimits,
    obeys_ignore_files: bool,
}

impl Router for ReadyPack<'_> {
    fn id(&self) -> &str {
        self.pack.id()
    }
    fn accepts(&self, path: &Path) -> bool {
        self.pack.accepts(path)
    }
    fn hidden(&self, relative: &str) -> bool {
        self.prepared.hides(relative)
    }
    fn obeys_ignore_files(&self) -> bool {
        self.obeys_ignore_files
    }
}

/// Read the settings of the project, prepare every pack, and walk the project. The preparation
/// runs before the walk, so a malformed configuration fails the run whatever files the project
/// holds.
fn prepare<'a>(
    request: &IndexRequest,
    languages: &[&'a dyn LanguagePack],
) -> Result<(Settings, Vec<ReadyPack<'a>>, Discovery), ScippyError> {
    let ids: Vec<&str> = languages.iter().map(|p| p.id()).collect();
    let settings = Settings::read(&request.root, &ids)?;
    let mut packs = Vec::with_capacity(languages.len());
    for pack in languages {
        let table = settings.table(pack.id());
        let prepared = pack.prepare(&table).map_err(ScippyError::Prepare)?;
        packs.push(ReadyPack {
            pack: *pack,
            limits: match request.limit_overrides {
                Some(overrides) => overrides.resolve(prepared.input_limits()),
                None => request.limits,
            },
            prepared,
            obeys_ignore_files: settings.ignore_files || pack.ignore_files_by_default(),
        });
    }
    let routers: Vec<&dyn Router> = packs.iter().map(|p| p as &dyn Router).collect();
    let limits: Vec<InputLimits> = packs.iter().map(|p| p.limits).collect();
    let found = project::discover(&request.root, &request.output, &routers, &limits)?;
    Ok((settings, packs, found))
}

/// What a walk of a project finds.
pub struct Discovered {
    /// The files that a run accepts, in walk order, each with the id of its pack.
    pub files: Vec<(ProjectRelativePath, String)>,
    /// The ignore files that the walk read, as a run records them in its inputs.
    pub ignore_files: Vec<String>,
    /// The manifests that are there and that a run reads, as it records them in its inputs.
    pub manifests: Vec<String>,
}

/// Walk a project as a run does. It reads no source file and writes nothing. `request.output` and
/// the limits act as in a run.
pub fn discover_files(
    request: &IndexRequest,
    languages: &[&dyn LanguagePack],
) -> Result<Discovered, ScippyError> {
    let (_, packs, found) = prepare(request, languages)?;
    let prepared = packs.iter().map(|p| &*p.prepared);
    let manifests = manifest_paths(prepared, &found.all_files).into_iter();
    // A root manifest is named also when it is not there.
    let manifests = manifests.filter(|path| found.root.join(path.as_str()).is_file());
    let manifests = manifests.map(|path| path.as_str().to_owned()).collect();
    let files = found.files.into_iter();
    let ignores = found.ignore_inputs.into_iter();
    Ok(Discovered {
        files: files
            .map(|f| (f.path, packs[f.pack].pack.id().to_owned()))
            .collect(),
        ignore_files: ignores
            .filter(|i| i.sha256.is_some())
            .map(|i| i.path)
            .collect(),
        manifests,
    })
}

/// The prepared packs, the discovered files, and the manifests of one project.
///
/// [`PreparedWorkspace::new`] reads the configuration of the packs, walks the project, and reads
/// the manifests. It reads no source file and writes nothing. [`analyze`] takes the workspace by
/// shared reference. The workspace keeps the source text that the analysis reads, so a second
/// analysis of the same workspace sees the same input.
pub struct PreparedWorkspace<'a> {
    request: IndexRequest,
    settings: Settings,
    packs: Vec<ReadyPack<'a>>,
    found: Discovery,
    manifests: ManifestStore,
    store: SourceStore,
}

impl<'a> PreparedWorkspace<'a> {
    /// Prepare every pack, discover the files, and read the manifests. A malformed
    /// configuration fails here, before the run reads or writes any output.
    pub fn new(
        request: &IndexRequest,
        languages: &[&'a dyn LanguagePack],
    ) -> Result<Self, ScippyError> {
        let mut stages = StageLog::new();
        let mark = stages.start();
        let (settings, packs, found) = prepare(request, languages)?;
        stages.add("discover", mark);
        let mark = stages.start();
        let prepared = packs.iter().map(|p| &*p.prepared);
        let manifests = ManifestStore::read(&found.root, prepared, &found.all_files);
        stages.add("manifests", mark);
        let limits: Vec<InputLimits> = packs.iter().map(|p| p.limits).collect();
        let store = SourceStore::new(
            &found.root,
            &found.files,
            &limits,
            request.read_hook.clone(),
        );
        stages.print("prepare");
        Ok(Self {
            request: request.clone(),
            settings,
            packs,
            found,
            manifests,
            store,
        })
    }

    /// The request that the workspace holds.
    pub fn request(&self) -> &IndexRequest {
        &self.request
    }

    /// The files that shape the facts and are no source: the settings, the ignore files and the
    /// manifests. Sorted by path.
    fn inputs(&self) -> Vec<AnalysisInput> {
        let mut inputs = self.manifests.inputs();
        inputs.push(self.settings.input());
        inputs.extend(self.found.ignore_inputs.iter().cloned());
        inputs.sort_by(|a, b| a.path.cmp(&b.path));
        inputs
    }

    /// The options that change the analysis, as text with a fixed order.
    fn options(&self) -> String {
        let limits = self.packs.iter().map(|p| (p.pack.id(), p.limits));
        format!(
            "input_limits={:?};package_name={:?};package_version={:?}",
            limits.collect::<Vec<_>>(),
            self.request.package_name,
            self.request.package_version,
        )
    }
}

/// The content of the manifests. The run reads each one once, so the hash that it records always
/// describes the text that the packs read.
struct ManifestStore(BTreeMap<ProjectRelativePath, std::io::Result<Vec<u8>>>);

impl ManifestStore {
    fn read<'p>(
        root: &Path,
        packs: impl Iterator<Item = &'p dyn PreparedPack>,
        files: &[ProjectFile],
    ) -> Self {
        let paths = manifest_paths(packs, files);
        let read = |path: ProjectRelativePath| {
            let bytes = std::fs::read(root.join(path.as_str()));
            (path, bytes)
        };
        Self(paths.into_iter().map(read).collect())
    }

    /// The record of each manifest. One that does not exist has no hash, so its later appearance
    /// counts as a change.
    fn inputs(&self) -> Vec<AnalysisInput> {
        let inputs = self.0.iter().map(|(path, read)| AnalysisInput {
            path: path.as_str().to_owned(),
            sha256: read.as_ref().ok().map(|bytes| sha256_hex(bytes)),
        });
        inputs.collect()
    }

    /// The manifests of a pack, and a problem for each one that cannot be read.
    fn of(
        &self,
        pack: &dyn PreparedPack,
        files: &[ProjectFile],
    ) -> (Vec<Manifest>, Vec<InputProblem>) {
        let paths = manifest_paths(std::iter::once(pack), files);
        let mut manifests = Vec::new();
        let mut problems = Vec::new();
        for path in paths {
            let text = match &self.0[&path] {
                Ok(bytes) => std::str::from_utf8(bytes).map_err(|e| e.to_string()),
                // Only the root manifest can be missing, and a project without one is normal.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => Err(e.to_string()),
            };
            match text {
                Ok(text) => manifests.push(Manifest {
                    text: text.to_owned(),
                    path,
                }),
                Err(error) => problems.push(InputProblem::at(
                    Severity::Warning,
                    Stage::Discover,
                    LossReason::ManifestError,
                    path.as_str(),
                    format!("ignored: the manifest cannot be read: {error}"),
                )),
            }
        }
        (manifests, problems)
    }
}

/// The manifests that these packs read, sorted: the root manifest of each, also when it is not
/// there, and those that each names among the files of the project.
fn manifest_paths<'p>(
    packs: impl Iterator<Item = &'p dyn PreparedPack>,
    files: &[ProjectFile],
) -> Vec<ProjectRelativePath> {
    let mut paths = Vec::new();
    for pack in packs {
        paths.extend(root_manifest(pack));
        paths.extend(pack.manifest_files(files));
    }
    paths.sort();
    paths.dedup();
    paths
}

fn root_manifest(pack: &dyn PreparedPack) -> Option<ProjectRelativePath> {
    ProjectRelativePath::new(pack.root_manifest()?).ok()
}

/// Analyze the workspace: resolve the references of each pack, and gather the facts.
///
/// The result exists also when the run lost input. Strictness is a separate decision of the
/// caller. An error that prevents a meaningful result stays an error.
///
/// The function writes no output file. [`AnalysisResult::write_trace`] writes the trace of the
/// request: call it after the strictness check passes, so that a refused run writes no file.
pub fn analyze(workspace: &PreparedWorkspace<'_>) -> Result<AnalysisResult, ScippyError> {
    let PreparedWorkspace {
        request,
        packs,
        found,
        store,
        ..
    } = workspace;
    let mut run = Run {
        workspace,
        report: IndexReport {
            files_discovered: found.files_discovered,
            discovery_skipped: found.files_skipped,
            diagnostics: found.diagnostics.clone(),
            lost_files: found.lost.clone(),
            ..Default::default()
        },
        losses: found.losses.clone(),
        facts: Facts::default(),
        stages: StageLog::new(),
        natives: Vec::new(),
    };
    // A pack that builds native modules runs before the packs that import them.
    let mut order: Vec<usize> = (0..packs.len()).collect();
    order.sort_by_key(|&index| !packs[index].prepared.builds_natives());
    for index in order {
        let pack = &packs[index];
        let files: Vec<&FoundFile> = found.files.iter().filter(|f| f.pack == index).collect();
        if !files.is_empty() {
            run.add_pack(pack, &files)?;
        }
    }
    let Run {
        mut report,
        losses,
        mut facts,
        mut stages,
        ..
    } = run;
    let mark = stages.start();
    let written = [&request.output].into_iter();
    let written = written.chain(&request.databases).chain(&request.trace);
    let written: Vec<PathBuf> = written.map(|p| project::absolute_output(p)).collect();
    facts.resolve(&found.root, &found.all_files, &written);
    report.diagnostics.append(&mut facts.diagnostics);
    stages.add("resolve", mark);
    let mark = stages.start();
    mark_stale(&mut facts.files, &mut report, store);
    stages.add("stale_files", mark);
    let mark = stages.start();
    let texts = facts.texts();
    report.lost_files.sort_by(|a, b| a.path.cmp(&b.path));
    report.lost_files.dedup_by(|b, a| a.path == b.path);
    let mut snapshot = Snapshot {
        run: RunInfo {
            tool_version: env!("CARGO_PKG_VERSION").to_owned(),
            project_root: found.root.to_string_lossy().into_owned(),
            options: workspace.options(),
            inputs: workspace.inputs(),
            probes: facts.probes,
        },
        files: facts.files,
        entities: facts.entities,
        outside: facts.outside,
        edges: facts.edges,
        losses: all_losses(&report, losses),
        diagnostics: report.diagnostics.iter().map(diagnostic_record).collect(),
    };
    snapshot.files.extend(lost_rows(&report));
    snapshot.canonicalize();
    report.count(&snapshot);
    stages.add("snapshot", mark);
    stages.print("run");
    Ok(AnalysisResult::new(
        snapshot,
        found.root.clone(),
        texts,
        report,
        request.trace.clone(),
    ))
}

/// A run while its packs are analyzed.
struct Run<'w> {
    workspace: &'w PreparedWorkspace<'w>,
    report: IndexReport,
    /// The losses that no lost file records.
    losses: Vec<InputLoss>,
    facts: Facts,
    stages: StageLog,
    /// The native modules of the packs that have run.
    natives: Vec<Native>,
}

impl Run<'_> {
    fn lose(&mut self, problem: InputProblem) {
        let (diagnostic, loss) = problem.into_parts();
        self.report.diagnostics.push(diagnostic);
        self.losses.push(loss);
    }

    /// Analyze the files of a pack, and declare its documents.
    fn add_pack(&mut self, ready: &ReadyPack<'_>, files: &[&FoundFile]) -> Result<(), ScippyError> {
        let ReadyPack { pack, prepared, .. } = ready;
        let workspace = self.workspace;
        let paths: Vec<ProjectRelativePath> = files.iter().map(|f| f.path.clone()).collect();
        let (manifests, mut problems) = workspace
            .manifests
            .of(&**prepared, &workspace.found.all_files);
        // The project model comes first: it names the files that another file shadows.
        let model = prepared.project_model(&paths, &manifests, &mut |p| problems.push(p));
        let reported: Vec<InputLoss> = problems.iter().map(|p| p.loss().clone()).collect();
        problems.into_iter().for_each(|p| self.lose(p));

        let mark = self.stages.start();
        let mut sources: Vec<SourceText> = Vec::with_capacity(files.len());
        let mut rows: Vec<FileFacts> = Vec::with_capacity(files.len());
        for file in files {
            if let Some(winner) = model.shadowed_by(&file.path) {
                self.report.files_shadowed += 1;
                let message =
                    format!("skipped: {winner} shadows this file, so no import reaches it");
                self.lose_file(
                    *pack,
                    file,
                    Stage::Identity,
                    LossReason::ShadowedFile,
                    message,
                );
                continue;
            }
            match workspace.store.get(file) {
                Ok(stored) => {
                    rows.push(FileFacts {
                        path: file.path.clone(),
                        status: FileStatus::Indexed,
                        pack: Some(pack.id().to_owned()),
                        language: Some(pack.scip_language().to_owned()),
                        sha256: Some(stored.sha256.clone()),
                        size: Some(stored.text.len() as u64),
                        stale: false,
                        references: Vec::new(),
                        sites: Vec::new(),
                    });
                    sources.push(SourceText {
                        path: file.path.clone(),
                        text: Arc::clone(&stored.text),
                    });
                }
                Err((reason, message)) => {
                    self.report.files_skipped += 1;
                    self.lose_file(*pack, file, Stage::Discover, *reason, message.clone());
                }
            }
        }
        self.stages.add("read_sources", mark);

        let mark = self.stages.start();
        let paths: Vec<ProjectRelativePath> = sources.iter().map(|s| s.path.clone()).collect();
        let mirrors = prepared.mirrors(&self.natives, &paths);
        let mut output = prepared.analyze(&PackInput {
            sources: &sources,
            manifests: &manifests,
            mirrors: &mirrors,
            reported: &reported,
        });
        self.natives.append(&mut output.natives);
        self.stages.add(pack.id(), mark);
        let losses = output.take_losses();
        self.report.diagnostics.append(&mut output.diagnostics);

        let mark = self.stages.start();
        let documents = self.add_files(rows, sources, &output, &losses);
        self.losses.extend(losses);
        let mut package = model.package();
        package.name = request_or(&workspace.request.package_name, package.name);
        package.version = request_or(&workspace.request.package_version, package.version);
        self.facts
            .add_pack(*pack, &*model, &package, output, &documents)?;
        self.stages.add("declare", mark);
        Ok(())
    }

    /// Add the row and the text of each file that has a document. A file without one is lost, for
    /// the reason that the pack gave.
    fn add_files(
        &mut self,
        rows: Vec<FileFacts>,
        sources: Vec<SourceText>,
        output: &PackOutput,
        losses: &[InputLoss],
    ) -> HashMap<ProjectRelativePath, FileIx> {
        let documents: std::collections::HashSet<&str> =
            output.documents.iter().map(|d| d.path.as_str()).collect();
        let mut files = HashMap::with_capacity(rows.len());
        for (row, source) in rows.into_iter().zip(sources) {
            let path = row.path.clone();
            if documents.contains(path.as_str()) {
                let file = self.facts.add_file(row, source.text);
                files.insert(path, file);
                continue;
            }
            let loss = losses.iter().find(|l| l.path() == Some(path.as_str()));
            let reason = loss.map_or(LossReason::UnclassifiedError, |l| l.reason);
            self.report.files_skipped += 1;
            let pack = row.pack.clone().unwrap_or_default();
            self.report.lose_file(path.as_str(), &pack, reason);
        }
        files
    }

    /// Lose a file that the pack accepts, with the diagnostic that says why.
    fn lose_file(
        &mut self,
        pack: &dyn LanguagePack,
        file: &FoundFile,
        stage: Stage,
        reason: LossReason,
        message: String,
    ) {
        self.report.lose_file(file.path.as_str(), pack.id(), reason);
        self.report.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage,
            file: Some(file.path.as_str().to_owned()),
            range: None,
            code: reason.code(),
            message,
        });
    }
}

fn request_or(wanted: &Option<String>, given: String) -> String {
    wanted.clone().unwrap_or(given)
}

/// Check each indexed file against the disk once more. The run indexed the content that it read
/// first, so a file that changed since is stale, not lost. The facts stay.
fn mark_stale(files: &mut [FileFacts], report: &mut IndexReport, store: &SourceStore) {
    let indexed = files.iter().filter(|f| f.status == FileStatus::Indexed);
    report.stale_files = store.stale(indexed.map(|f| f.path.as_str()));
    for file in files {
        file.stale = report
            .stale_files
            .binary_search_by(|path| path.as_str().cmp(file.path.as_str()))
            .is_ok();
    }
    for path in &report.stale_files {
        report.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage: Stage::Discover,
            file: Some(path.clone()),
            range: None,
            code: "stale-file",
            message: "the file on disk differs from the content that the run indexed".to_string(),
        });
    }
}

/// The rows of the files that the run lost before a pack analyzed them.
fn lost_rows(report: &IndexReport) -> Vec<FileFacts> {
    let rows = report.lost_files.iter().filter_map(|lost| {
        Some(FileFacts {
            path: ProjectRelativePath::new(&lost.path).ok()?,
            status: FileStatus::Lost(lost.reason),
            pack: lost.pack.clone(),
            language: None,
            sha256: None,
            size: None,
            stale: false,
            references: Vec::new(),
            sites: Vec::new(),
        })
    });
    rows.collect()
}

fn diagnostic_record(d: &Diagnostic) -> AnalysisDiagnostic {
    AnalysisDiagnostic {
        severity: d.severity,
        stage: d.stage,
        file: d.file.clone(),
        range: d.range,
        code: d.code.to_owned(),
        message: d.message.clone(),
    }
}

/// The losses of a run: one for each lost file that is not shadowed, the records of the
/// producers, and the fallback for an error diagnostic that no record explains.
///
/// A record explains a diagnostic when the code of its reason is the code of the diagnostic and
/// its path is the path of the diagnostic. A diagnostic with no path needs a `Run` record.
fn all_losses(report: &IndexReport, mut losses: Vec<InputLoss>) -> Vec<InputLoss> {
    let lost = report.lost_files.iter();
    losses.extend(
        lost.filter(|f| f.reason != LossReason::ShadowedFile)
            .map(|f| InputLoss::at_text(&f.path, f.reason)),
    );
    let errors = report.diagnostics.iter();
    let unexplained = errors
        .filter(|d| d.severity == Severity::Error)
        .filter(|d| {
            let explains =
                |l: &InputLoss| l.reason.code() == d.code && l.path() == d.file.as_deref();
            !losses.iter().any(explains)
        })
        .count();
    if unexplained > 0 {
        losses.push(InputLoss::run(LossReason::UnclassifiedError));
    }
    losses
}
