//! The persistent metalayer: a typed SQLite read model of one Scippy analysis.
//!
//! [`Metalayer::publish`] replaces all facts with the facts of one run and commits one revision.
//! [`Metalayer::view`] reads one revision in one transaction. The tables are in
//! The database is rebuildable: the SCIP file stays the canonical output.

mod identity;
mod index_run;
mod publish;
mod publish_incremental;
mod publish_key;
mod query;
mod read;
mod rebind;
mod records;
mod schema;
mod scope;
mod strictness;

use std::path::Path;

use rusqlite::Connection;
use scippy_core::{AnalysisResult, ScippyError};

pub use scippy_core::{Bound, KeptBound, ReferenceKind};

pub use identity::{
    AcceptAction, AcceptResult, Annotation, AnnotationEntry, AnnotationFilter, BindOutcome, Entity,
    EntityDetail, EntityKind, Family, FixedIds, IDENTITY_VERSION, IdSource, IdentityError,
    IdentityOptions, IdentityProbe, IdentityStore, Locator, LocatorMatch, OutcomeRow, StatusEntry,
    SystemIds, Tier, default_identity_path,
};
pub use index_run::{
    IndexFailure, IndexRun, Publication, PublishTarget, SnapshotFacts, index_and_publish,
};
pub use publish::{PublishOptions, Published};
pub use query::{Counts, Probe, SymbolRecord};
pub use query::{EdgeQuery, RelationQuery, RelationRecord};
pub use query::{FileState, compare_file};
pub use read::View;
pub use rebind::RebindReport;
pub use records::{
    DiagnosticRecord, EdgeKind, EdgeRecord, FileRecord, FileStatus, InputRecord, OccurrenceRecord,
    OccurrenceRole, OutcomeKind, ReferenceQuery, ReferenceRecord, RelationKind, RevisionInfo,
    RootSetInfo, SiteRecord, Source, StoredOutcome, SupportRecord, SymbolRef,
};
pub use schema::SCHEMA_VERSION;
pub use scope::{
    Scope, ScopeDiagnostic, ScopeFile, ScopeLoss, ScopeResult, check_result, check_view,
};
pub use strictness::{Refusal, Strictness};

/// A local read model. Each publish replaces the facts of the previous revision.
pub struct Metalayer {
    db: Connection,
    read_only: bool,
}

impl Metalayer {
    /// Open or create the database.
    ///
    /// A database with an older format version is dropped and rebuilt. The function prints one
    /// line to the standard error stream. A database with a newer version is refused.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ScippyError> {
        Ok(Self {
            db: schema::open(path.as_ref(), None)?,
            read_only: false,
        })
    }

    /// [`Metalayer::open`] for a run that knows its root set. A rebuild of an older database
    /// checks the stored root set and the other refusals of `guard` first. A refusal leaves the
    /// database as it was.
    pub(crate) fn open_guarded(
        path: &Path,
        guard: &schema::RebuildGuard<'_>,
    ) -> Result<Self, ScippyError> {
        Ok(Self {
            db: schema::open(path, Some(guard))?,
            read_only: false,
        })
    }

    /// Open the database for reading. It never writes, creates, or rebuilds the file.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, ScippyError> {
        Ok(Self {
            db: schema::open_read_only(path.as_ref())?,
            read_only: true,
        })
    }

    /// Replace all facts with the facts of `result`, and commit one revision. The SCIP bytes
    /// of the revision come from `result` only: [`AnalysisResult::scip_bytes`] encodes them once,
    /// and the caller writes the same bytes to the file.
    ///
    /// The function refuses a result with lost input when `options.record_strict` is set. It
    /// returns [`ScippyError::Incomplete`] and writes nothing.
    pub fn publish(
        &mut self,
        result: &AnalysisResult,
        options: &PublishOptions,
    ) -> Result<Published, ScippyError> {
        if self.read_only {
            return Err(ScippyError::Storage(
                "the metalayer database is open for reading".into(),
            ));
        }
        publish::publish(&mut self.db, result, options, None)
    }

    /// [`Metalayer::publish`], and rebind the identity store at `identity` to the new facts.
    ///
    /// The store is created when it does not exist. The function commits the identity store
    /// first and the facts store second. When the second commit fails, the next publish keeps
    /// the ids: every entity matches by tier T1. The root-set guard of the identity store uses
    /// `options.replace_root_set`.
    pub fn publish_with_identity(
        &mut self,
        result: &AnalysisResult,
        options: &PublishOptions,
        identity: &Path,
    ) -> Result<Published, ScippyError> {
        self.publish_with_identity_ids(result, options, identity, &SystemIds)
    }

    /// [`Metalayer::publish_with_identity`] with a chosen id source. Tests use a fixed source.
    pub fn publish_with_identity_ids(
        &mut self,
        result: &AnalysisResult,
        options: &PublishOptions,
        identity: &Path,
        ids: &dyn IdSource,
    ) -> Result<Published, ScippyError> {
        if self.read_only {
            return Err(ScippyError::Storage(
                "the metalayer database is open for reading".into(),
            ));
        }
        publish::publish(&mut self.db, result, options, Some((identity, ids)))
    }

    /// Start one read transaction. The result is `None` when nothing is published.
    pub fn view(&mut self) -> Result<Option<View<'_>>, ScippyError> {
        let tx = self.db.transaction().map_err(schema::storage)?;
        View::begin(tx)
    }
}

#[cfg(test)]
mod differential;
#[cfg(test)]
mod identity_migrate_tests;
#[cfg(test)]
mod identity_ops_tests;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod publish_incremental_tests;
#[cfg(test)]
mod rebind_note_tests;
#[cfg(test)]
mod rebind_tests;
#[cfg(test)]
mod tests;
