//! Language-neutral Scippy indexing API.
//!
//! [`analyze`] runs the whole pipeline on a [`PreparedWorkspace`]: it routes each file to a
//! language pack, the pack declares and resolves its files, and the core gives each declaration
//! its symbol and gathers the facts in one [`Snapshot`]. It returns an [`AnalysisResult`]. The
//! caller checks its strictness, and then takes the SCIP index with
//! [`AnalysisResult::scip_bytes`] and writes it with [`write_scip`].
//!
//! The public surface has three parts:
//! - the operation and its request, workspace, result, and report: [`analyze`],
//!   [`IndexRequest`], [`PreparedWorkspace`], [`AnalysisResult`], [`IndexReport`];
//! - the language-pack contract: [`LanguagePack`] and the types that a pack returns;
//! - the error and diagnostic types.

mod data_pack;
mod declare;
mod engine;
mod error;
mod facts;
mod hierarchy;
mod ignores;
mod language;
mod links;
mod project;
mod report;
mod result;
mod run;
mod settings;
mod source;
mod stagelog;

/// The shared vocabulary lives in `scippy-model`. These re-exports are the part that a pack and a
/// caller of [`analyze`] need.
pub use scippy_model::{
    DeclKind, Descriptor, Diagnostic, Digests, IdentityFamily, InputLoss, InputProblem, LossReason,
    LossScope, LostFile, OutlineKind, OutlineRecord, Package, ProjectRelativePath, ReferenceKind,
    Scope, Severity, Snapshot, Stage, SymbolId, SymbolKind,
};

pub use data_pack::DataPack;
pub use error::{PrepareError, ScippyError};
pub use language::{
    Identity, LanguagePack, LinkPlace, LinkStyle, Manifest, OutsideIdentity, Owner,
    PackDeclaration, PackDocument, PackInput, PackLink, PackOutput, PackReference, PackTarget,
    PackUnit, PreparedPack, ProjectModel, Reach, SourceText,
};
pub use project::{InputLimits, LimitOverrides, ProjectFile};
pub use report::IndexReport;
#[cfg(feature = "test-support")]
pub use result::encode_calls;
pub use result::{AnalysisResult, write_scip};
pub use run::{Discovered, IndexRequest, PreparedWorkspace, analyze, discover_files};
#[doc(hidden)]
pub use source::ReadHook;
/// The stage timers, for the other crates of the workspace. They print only when
/// `SCIPPY_STAGE_LOG` is set.
#[doc(hidden)]
pub use stagelog::{Mark as StageMark, StageLog};
