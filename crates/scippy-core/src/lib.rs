//! Language-neutral Scippy indexing API.
//!
//! [`index`] runs the whole pipeline: it walks the project, routes each file to a
//! language pack, extracts declarations, resolves references with a private binding engine,
//! reconciles the engine results with the declarations by source span, assigns symbol
//! identities, and writes a SCIP index.
//!
//! The public surface has four parts:
//! - the operation and its request and report: [`index`], [`IndexRequest`], [`IndexMode`],
//!   [`IndexReport`], with the shorthands [`index_project`], [`index_project_with_snapshot`],
//!   and [`index_project_for_publish`];
//! - the language-pack contract: [`LanguagePack`] and the types that a pack returns;
//! - [`Session`], an opt-in object that keeps resolution results between calls of `index` in one
//!   process (see the module `session` docs for the limits);
//! - the error and diagnostic types.
//!
//! The binding engine, the parse trees, and the SCIP protobuf types stay private.

mod bindings;
mod cache;
mod emit;
mod error;
mod extract;
mod identity;
mod inherit;
mod language;
mod pipeline;
mod positions;
mod project;
mod reconcile;
mod report;
mod schedule;
mod session;
mod snapshot;
mod source;

pub use snapshot::{
    AnalysisDiagnostic, AnalysisDocument, AnalysisEdge, AnalysisFile, AnalysisInput,
    AnalysisOccurrence, AnalysisReference, AnalysisSite, AnalysisSnapshot, AnalysisSymbol,
    DeclRecord, INCOMPLETE_CODES, OutlineKind, OutlineRecord, ReferenceOutcome, file_status,
};

use bindings::ResolveMemo;
pub use bindings::{Bound, ResolveLimits, ShardRun, prebuild_assets};
pub use emit::{SymbolKind, write_scip};
pub use error::ScippyError;
pub use identity::{Descriptor, Package};
pub use language::{
    Analysis, BindingRules, Builtins, DeclKind, DependencyAlias, Dialect, Engine, ExternalAsset,
    ExternalIdentity, ExtraFile, ExtraFiles, ExtractionSpec, HierarchyFailure, Identity,
    IdentityFamily, LanguagePack, Manifest, NativeAnalysis, NativeDeclaration, NativeDocument,
    NativeInput, NativeLink, NativeOutput, NativeReference, NativeSource, NativeTarget,
    ProjectFile, ProjectModel, Reach, ReferenceKind, ReferenceRole, RootMode, Scope, SupportFile,
    VirtualSymbol, WalkRules,
};
pub use pipeline::discover_files;
/// The stage timers, for the other crates of the workspace. They print only when
/// `SCIPPY_SHARD_LOG` is set.
#[doc(hidden)]
pub use pipeline::{Mark as StageMark, StageLog};
pub use project::{InputLimits, ProjectRelativePath};
pub use report::{
    BoundedCounts, Diagnostic, IndexReport, LostFile, MultiTargetStats, RootReuse, SearchWork,
    Severity, Stage,
};
pub use session::Session;
#[doc(hidden)]
pub use source::ReadHook;

use std::path::PathBuf;

/// What to index and where to write the result.
#[derive(Clone, Debug)]
pub struct IndexRequest {
    pub root: PathBuf,
    pub output: PathBuf,
    /// Fail when the run lost input: the snapshot field `input_complete` is false. A failed
    /// run writes no output file.
    pub strict: bool,
    /// Read the project root only. The run ignores every extra root that a pack names, such as
    /// the `[[root]]` tables and the `roots_file` of a Loci vault.
    pub project_root_only: bool,
    /// Keep the extra roots as link targets. The packs still name the roots, and the Loci pack
    /// resolves links against their file lists. No pack with a binding engine parses a file of
    /// a root. Exclusive with `project_root_only`.
    pub roots_links_only: bool,
    pub limits: InputLimits,
    /// Replace the package name that the language pack chooses for a project without a manifest.
    pub package_name: Option<String>,
    /// Replace the package version that the language pack chooses.
    pub package_version: Option<String>,
    /// Write one line for each reference location to this file. It is a debugging report.
    /// The file is not part of the index.
    pub trace: Option<PathBuf>,
    /// The number of shards that run at once. The output does not depend on it.
    pub jobs: usize,
    /// The number of threads that resolve the references of one shard. The output does not
    /// depend on it. `None` gives each shard its share of `jobs`: `jobs` divided by the number of
    /// shards that run at once, at least 1. Then the shard threads times the resolve threads do
    /// not exceed `jobs`.
    pub resolve_threads: Option<usize>,
    /// The number of threads that build the graphs of the files of one shard. The output does
    /// not depend on it, with the graph cache on or off. `None` uses the rule of
    /// `resolve_threads`. More threads raise the peak memory of a shard.
    pub build_threads: Option<usize>,
    /// The shards run together only while the sum of their memory estimates stays under this
    /// many bytes. A shard over the budget runs alone.
    pub memory_budget: u64,
    /// Reuse file graphs from this disposable SQLite cache.
    pub graph_cache: Option<PathBuf>,
    /// The cache file keeps under this many bytes. After a run, the cache deletes its least
    /// recently used rows to fit. Zero means no cap.
    pub graph_cache_max_bytes: u64,
    /// How long a cache query waits for a locked cache file. A timeout turns the cache off.
    pub graph_cache_timeout: std::time::Duration,
    /// Take the saved output of a shard when none of its inputs changed. The output of a shard
    /// is its facts and its raw bindings. The graph cache file holds it, so this needs the graph
    /// cache. A shard is reused only when a fingerprint of the whole index context matches:
    /// the executable, the pack, the options, the limits, the manifests, the paths of every
    /// file, and the content of the shard and of its dependency shards. The output is the same
    /// with the option on or off. It is on by default, and it takes effect only when
    /// `graph_cache` is set and the run has no `Session` memo. Other runs index every root and
    /// report no reuse.
    pub reuse_unchanged_roots: bool,
    /// Limits for the work of the search for each reference. A bounded search has no target.
    /// They do not change the graph cache.
    pub resolve_limits: ResolveLimits,
    /// The memo of a [`Session`]. A plain request has none.
    pub(crate) memo: Option<ResolveMemo>,
    /// A test hook. The run calls it after it reads a project source file. See [`ReadHook`].
    #[doc(hidden)]
    pub read_hook: Option<ReadHook>,
}

impl IndexRequest {
    /// Which roots the run reads. Both flags set is an invalid request.
    pub fn root_mode(&self) -> Result<RootMode, ScippyError> {
        RootMode::from_flags(self.project_root_only, self.roots_links_only).ok_or_else(|| {
            ScippyError::InvalidRequest(
                "project_root_only and roots_links_only exclude each other".to_string(),
            )
        })
    }

    pub fn new(root: impl Into<PathBuf>, output: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            output: output.into(),
            strict: false,
            project_root_only: false,
            roots_links_only: false,
            limits: InputLimits::default(),
            package_name: None,
            package_version: None,
            trace: None,
            jobs: schedule::default_jobs(),
            resolve_threads: None,
            build_threads: None,
            memory_budget: schedule::DEFAULT_MEMORY_BUDGET,
            graph_cache: None,
            graph_cache_max_bytes: cache::DEFAULT_MAX_BYTES,
            graph_cache_timeout: std::time::Duration::from_secs(30),
            reuse_unchanged_roots: true,
            resolve_limits: ResolveLimits::default(),
            memo: None,
            read_hook: None,
        }
    }
}

/// What a run does with its results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexMode {
    /// Write `request.output`. Build no snapshot, unless the request is strict.
    Write,
    /// Write `request.output` and return the snapshot.
    WriteWithSnapshot,
    /// Return the snapshot and do not write `request.output`. The caller writes `snapshot.scip`
    /// with [`write_scip`] when it chooses.
    SnapshotOnly,
}

/// The result of [`index`].
#[derive(Debug)]
pub struct IndexOutput {
    pub report: IndexReport,
    /// The facts of the run. It is `Some` for every mode but [`IndexMode::Write`].
    pub snapshot: Option<AnalysisSnapshot>,
}

/// Index the project at `request.root` as `mode` says.
pub fn index(
    request: &IndexRequest,
    languages: &[&dyn LanguagePack],
    mode: IndexMode,
) -> Result<IndexOutput, ScippyError> {
    let (report, snapshot) = match mode {
        IndexMode::Write => (pipeline::run(request, languages)?, None),
        IndexMode::WriteWithSnapshot | IndexMode::SnapshotOnly => {
            let write_output = mode == IndexMode::WriteWithSnapshot;
            let (report, snapshot) = pipeline::run_with_snapshot(request, languages, write_output)?;
            (report, Some(snapshot))
        }
    };
    Ok(IndexOutput { report, snapshot })
}

/// Index the project at `request.root` and write the SCIP file to `request.output`.
pub fn index_project(
    request: &IndexRequest,
    languages: &[&dyn LanguagePack],
) -> Result<IndexReport, ScippyError> {
    pipeline::run(request, languages)
}

/// Index the project and return the facts used to write the SCIP file.
pub fn index_project_with_snapshot(
    request: &IndexRequest,
    languages: &[&dyn LanguagePack],
) -> Result<(IndexReport, AnalysisSnapshot), ScippyError> {
    pipeline::run_with_snapshot(request, languages, true)
}

/// Index the project like [`index_project_with_snapshot`], but do not write `request.output`.
/// The caller writes `snapshot.scip` with [`write_scip`] when it chooses.
pub fn index_project_for_publish(
    request: &IndexRequest,
    languages: &[&dyn LanguagePack],
) -> Result<(IndexReport, AnalysisSnapshot), ScippyError> {
    pipeline::run_with_snapshot(request, languages, false)
}
