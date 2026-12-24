//! Language-neutral Scippy indexing API.
//!
//! [`analyze`] runs the whole pipeline on a [`PreparedWorkspace`]: it walks the project, routes
//! each file to a language pack, extracts declarations, resolves references with a private
//! binding engine, reconciles the engine results with the declarations by source span, and
//! assigns symbol identities. It returns one [`AnalysisResult`]. The caller checks its
//! strictness, then encodes the SCIP index once with [`AnalysisResult::encode_scip`] and
//! writes it with [`write_scip`].
//!
//! The public surface has four parts:
//! - the operation and its request, workspace, result, and report: [`analyze`],
//!   [`IndexRequest`], [`PreparedWorkspace`], [`AnalysisResult`], [`IndexReport`];
//! - the language-pack contract: [`LanguagePack`] and the types that a pack returns;
//! - [`Session`], an opt-in object that keeps resolution results between calls of `analyze` in
//!   one process (see the module `session` docs for the limits);
//! - the error and diagnostic types.
//!
//! The binding engine, the parse trees, and the SCIP protobuf types stay private.

mod bindings;
mod cache;
mod emit;
mod engine;
mod error;
mod extract;
mod identity;
mod inherit;
mod language;
mod pipeline;
mod project;
mod reconcile;
mod report;
mod result;
mod schedule;
mod session;
mod snapshot;
mod source;
mod stagelog;

/// The shared vocabulary lives in `scippy-model`. These re-exports keep the paths of this crate.
pub use scippy_model::{
    AmbiguityKind, AnalysisDiagnostic, AnalysisDocument, AnalysisEdge, AnalysisFile, AnalysisInput,
    AnalysisOccurrence, AnalysisReference, AnalysisSite, AnalysisSymbol, Bound, Candidates,
    DeclKind, DeclRecord, Diagnostic, IdentityFamily, InputLoss, InputProblem, KeptBound,
    LossReason, LossScope, LostFile, OutlineKind, OutlineRecord, ProjectRelativePath,
    ReferenceKind, ReferenceOutcome, Role, Scope, SearchWork, Severity, Stage, SymbolId,
    SymbolKind, TooFewCandidates, input_complete, lost_inside,
};

use bindings::ResolveMemo;
pub use bindings::{ResolveLimits, ResolveMemo as Memo, ShardRun, prebuild_assets};
pub use emit::write_scip;
pub use engine::{EngineLanguage, analyze_with_engine};
pub use error::{PrepareError, ScippyError};
pub use extract::BodyDigests;
pub use identity::{Descriptor, Package};
pub use language::{
    Analysis, BindingRules, Builtins, DependencyAlias, Dialect, Engine, ExternalAsset,
    ExternalIdentity, ExtraFiles, ExtractionSpec, HeaderSupertype, HierarchyFailure, Identity,
    LanguagePack, Manifest, NativeAnalysis, NativeDeclaration, NativeDocument, NativeInput,
    NativeLink, NativeManifest, NativeOutput, NativeReference, NativeSource, NativeSupertype,
    NativeTarget, PreparedPack, ProjectModel, Reach, Redeclaration, ReferenceRole, RootMode,
    SupportFile, VirtualSymbol, WalkRules,
};
pub use pipeline::{PreparedWorkspace, analyze, discover_files};
pub use project::{ExtraFile, InputLimits, LimitOverrides, ProjectFile};
pub use report::{BoundedCounts, IndexReport, MultiTargetStats, RootReuse};
#[cfg(feature = "test-support")]
pub use result::encode_calls;
pub use result::{AnalysisParts, AnalysisResult};
pub use session::Session;
#[doc(hidden)]
pub use source::ReadHook;
/// The stage timers, for the other crates of the workspace. They print only when
/// `SCIPPY_SHARD_LOG` is set.
#[doc(hidden)]
pub use stagelog::{Mark as StageMark, StageLog};

use std::path::PathBuf;

/// What to index and where to write the result.
#[derive(Clone, Debug)]
pub struct IndexRequest {
    pub root: PathBuf,
    pub output: PathBuf,
    /// Which roots the run reads: the project root and the extra roots, the project root only,
    /// or the extra roots as link targets. See [`RootMode`].
    pub root_mode: RootMode,
    pub limits: InputLimits,
    /// Take the input limits from the packs. When this is set, the run prepares each pack once,
    /// asks the first pack that has limits for them, and applies these overrides on top. The
    /// field `limits` then does not apply. The workspace keeps the limits that it resolved.
    pub limit_overrides: Option<LimitOverrides>,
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
    pub fn new(root: impl Into<PathBuf>, output: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            output: output.into(),
            root_mode: RootMode::All,
            limits: InputLimits::default(),
            limit_overrides: None,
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
