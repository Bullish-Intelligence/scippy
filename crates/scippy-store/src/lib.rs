//! The store: the canonical facts projection and the durable identity projection.
//!
//! The crate depends on `scippy-model` and SQLite only. Both databases are projections: the
//! facts file is disposable and rebuilt when its schema version changes; the identity file is
//! durable and migrated forward with its annotations.

mod error;
mod facts;
pub mod identity;
mod schema;

pub use error::StoreError;
pub use facts::{FactsStore, PublishedSnapshot, snapshot_digest};
pub use identity::{
    AcceptAction, AcceptResult, Annotation, AnnotationEntry, AnnotationFilter, BindOptions,
    BindOutcome, BindReport, Entity, EntityDetail, EntityKind, Family, FixedIds, IDENTITY_VERSION,
    IdSource, IdentityError, IdentityOptions, IdentityProbe, IdentityStore, Locator, LocatorMatch,
    MIN_BODY_TOKENS, OutcomeRow, PreviousFiles, StatusEntry, SystemIds, Tier,
    default_identity_path,
};
pub use schema::SCHEMA_VERSION;
