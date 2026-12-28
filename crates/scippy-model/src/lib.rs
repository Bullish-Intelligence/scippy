//! The shared vocabulary of Scippy: typed facts, paths, symbols, spans, losses, and diagnostics.
//!
//! This crate holds the types that every stage of an analysis run shares. It does no work: no
//! file access, no parsing, and no resolution. It depends on no other crate of the workspace.
//! A constructor proves a value once ([`ProjectRelativePath::new`], [`SymbolId::global`],
//! [`Candidates::new`]), and no later stage checks it again.

mod candidates;
mod canonical;
mod diagnostic;
mod digest;
mod kind;
mod loss;
mod path;
mod records;
mod span;
mod symbol;

pub use candidates::{Candidates, TooFewCandidates};
pub use canonical::{
    BaseKind, Code, Declaration, Digests, Edge, EdgeKind, Entity, EntityId, EntityKey,
    EntityOriginKey, FileFacts, FileIx, FileStatus, KeyPart, Kind, Link, OutsideEntity, OutsideId,
    Package, Reference, ReferenceUse, RunInfo, Site, Snapshot, Span, Target,
};
pub use diagnostic::{Diagnostic, LostFile, Severity, Stage};
pub use digest::sha256_hex;
pub use kind::{DeclKind, ReferenceKind, Role, Scope};
pub use loss::{InputLoss, InputProblem, LossReason, LossScope, input_complete, lost_inside};
pub use path::{PathError, ProjectRelativePath};
pub use records::{
    AmbiguityKind, AnalysisDiagnostic, AnalysisInput, IdentityFamily, Outcome, OutlineKind,
    OutlineRecord, PathProbe,
};
pub use span::{LineIndex, Range};
pub use symbol::{Descriptor, SymbolError, SymbolId, SymbolKind, unfit_field};
