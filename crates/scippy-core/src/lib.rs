//! Language-neutral Scippy indexing API.
//!
//! [`analyze`] runs the whole pipeline on a [`PreparedWorkspace`]: it walks the project, routes
//! each file to a language pack, the pack declares and resolves its files, the core reconciles
//! targets with declarations by source span, and assigns symbol identities. It returns one
//! [`AnalysisResult`]. The caller checks its strictness, then encodes the SCIP index once with
//! [`AnalysisResult::encode_scip`] and writes it with [`write_scip`].
//!
//! The public surface has four parts:
//! - the operation and its request, workspace, result, and report: [`analyze`],
//!   [`IndexRequest`], [`PreparedWorkspace`], [`AnalysisResult`], [`IndexReport`];
//! - the language-pack contract: [`LanguagePack`] and the types that a pack returns;
//! - the error and diagnostic types.
//!
//! The binding engine, the parse trees, and the SCIP protobuf types stay private.

mod canonical_result;
mod cross_links;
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
mod snapshot;
mod source;
mod stagelog;

/// The shared vocabulary lives in `scippy-model`. These re-exports keep the paths of this crate.
pub use scippy_model::{
    AmbiguityKind, AnalysisDiagnostic, AnalysisDocument, AnalysisEdge, AnalysisFile, AnalysisInput,
    AnalysisOccurrence, AnalysisReference, AnalysisSite, AnalysisSymbol, BaseKind, Bound,
    Candidates, Code, DeclKind, DeclRecord, Diagnostic, Digests, Entity as FactEntity, EntityId,
    EntityKey, EntityOriginKey, FactSpan, FileFacts as CanonicalFileFacts, FileIx, FileStatus,
    IdentityFamily, InputLoss, InputProblem, KeptBound, KeyPart, Kind as FactKind, LossReason,
    LossScope, LostFile, Outcome as FactOutcome, OutlineKind, OutlineRecord, OutsideEntity,
    OutsideId, PackageKey, ProjectRelativePath, Reference as FactReference, ReferenceKind,
    ReferenceOutcome, Relation, RelationEnd, RelationKind, Role, RunInfo, Scope, SearchWork,
    Severity, Site as FactSite, Snapshot, Stage, SymbolId, SymbolKind, Target as FactTarget,
    TooFewCandidates, Unit, input_complete, lost_inside,
};

pub use cross_links::{MENTION_KIND, NOTE_LINK, NOTE_MENTION};
pub use emit::write_scip;
pub use engine::{EngineLanguage, analyze_with_engine};
pub use error::{PrepareError, ScippyError};
pub use extract::BodyDigests;
pub use identity::{Descriptor, Package};
pub use language::{
    DependencyAlias, Engine, ExternalIdentity, ExtraFiles, HeaderSupertype, HierarchyFailure,
    Identity, LanguagePack, Manifest, NativeAnalysis, NativeDeclaration, NativeDocument,
    NativeInput, NativeLink, NativeManifest, NativeOutput, NativeReference, NativeSource,
    NativeSupertype, NativeTarget, PreparedPack, ProjectModel, Reach, Redeclaration, ReferenceRole,
    RootMode, VirtualSymbol, WalkRules,
};
pub use pipeline::{PreparedWorkspace, analyze, discover_files};
pub use project::{ExtraFile, InputLimits, LimitOverrides, ProjectFile};
pub use report::{BoundedCounts, IndexReport, MultiTargetStats, RootReuse};
#[cfg(feature = "test-support")]
pub use result::encode_calls;
pub use result::{AnalysisParts, AnalysisResult};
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
            jobs: std::thread::available_parallelism().map_or(1, |n| n.get()),
            read_hook: None,
        }
    }
}
