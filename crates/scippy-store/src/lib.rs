//! The two databases of a project.
//!
//! - The facts database holds one published [`Snapshot`](scippy_model::Snapshot). A run makes it
//!   again. [`Facts`] answers the questions of a reader.
//! - The identity database holds the durable ids of the declarations and the annotations on
//!   them. Only the user has this data, so the code never drops it.
//!
//! The crate depends on `scippy-model` and SQLite only.

mod disk;
mod error;
mod facts;
pub mod identity;
mod query;
mod schema;

pub use disk::{FileState, Source, compare_file, file_state, input_state, source};
pub use error::StoreError;
pub use facts::{
    FACTS_VERSION, FactsStore, PublishOptions, PublishedFacts, Revision, snapshot_digest,
};
pub use identity::{
    AcceptAction, AcceptResult, Annotation, AnnotationEntry, AnnotationFilter, BindOptions,
    BindOutcome, BindReport, Entity, EntityDetail, EntityKind, Family, FixedIds, IDENTITY_VERSION,
    IdSource, IdentityError, IdentityOptions, IdentityStore, Locator, LocatorMatch,
    MIN_BODY_TOKENS, OutcomeRow, PreviousFiles, StatusEntry, SystemIds, Tier,
    default_identity_path,
};
pub use query::{Counts, EdgeQuery, Facts, Relation, RelationQuery, Symbol};
