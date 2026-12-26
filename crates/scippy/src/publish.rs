//! Publish one snapshot: bind the durable ids, then write the facts.

use std::path::PathBuf;

use scippy_model::{Snapshot, sha256_hex};
use scippy_store::{
    BindOptions, BindReport, FactsStore, IdSource, IdentityOptions, IdentityStore, MIN_BODY_TOKENS,
    StoreError, SystemIds, default_identity_path, snapshot_digest,
};

use crate::Indexed;

/// The databases of a publish, and how it binds.
#[derive(Clone, Debug)]
pub struct Databases {
    /// The facts database. It is disposable.
    pub facts: PathBuf,
    /// The identity database. It holds the annotations.
    pub identity: PathBuf,
    /// Bind the identity database to this project root when it holds another one.
    pub replace_root_set: bool,
    /// The smallest body that a body digest can bind.
    pub min_body_tokens: i64,
}

impl Databases {
    /// The facts database at `facts`, with the identity database next to it.
    pub fn new(facts: impl Into<PathBuf>) -> Self {
        let facts = facts.into();
        Self {
            identity: default_identity_path(&facts),
            facts,
            replace_root_set: false,
            min_body_tokens: MIN_BODY_TOKENS,
        }
    }
}

/// What one publish did.
#[derive(Clone, Debug)]
pub struct Published {
    /// What the rebinding did.
    pub bind: BindReport,
    /// The revision of the facts database.
    pub revision: String,
    /// The facts database held this revision already.
    pub skipped: bool,
}

/// Bind the declarations of `snapshot` to the identity database, then publish the facts.
///
/// The snapshot must be canonical, as [`Indexed::snapshot`] is. The identity database belongs
/// to one project root: another root is refused before anything is written, unless
/// `replace_root_set` is set. The identity database commits first. When the facts are not
/// written after that, the next publish finds the store bound and binds nothing again.
pub fn publish(
    snapshot: &Snapshot,
    databases: &Databases,
    ids: &dyn IdSource,
) -> Result<Published, StoreError> {
    let mut identity_options =
        IdentityOptions::with_root_key(sha256_hex(snapshot.run.project_root.as_bytes()));
    identity_options.replace_root_set = databases.replace_root_set;
    let mut identity = IdentityStore::open(&databases.identity, &identity_options)?;
    let mut facts = FactsStore::open(&databases.facts)?;
    let revision = snapshot_digest(snapshot);
    let mut options = BindOptions::new(revision.clone());
    options.previous = facts.previous_files()?;
    options.min_body_tokens = databases.min_body_tokens;
    let bind = identity.bind(snapshot, &options, ids)?;
    let written = facts.publish_canonical(snapshot, revision)?;
    Ok(Published {
        bind,
        revision: written.revision,
        skipped: written.skipped,
    })
}

impl Indexed {
    /// [`publish`] the snapshot of this run, with new ids from the system.
    pub fn publish(&self, databases: &Databases) -> Result<Published, StoreError> {
        publish(self.snapshot(), databases, &SystemIds)
    }
}
