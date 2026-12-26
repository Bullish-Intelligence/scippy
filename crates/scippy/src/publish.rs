//! Publish one run: bind the durable ids, and store the facts.

use std::path::PathBuf;

use scippy_model::sha256_hex;
use scippy_store::{
    BindOptions, BindReport, FactsStore, IdSource, IdentityOptions, IdentityStore, PublishOptions,
    SystemIds, default_identity_path,
};

use crate::{Error, Indexed};

/// The databases of a publish, and how it publishes.
#[derive(Clone, Debug)]
pub struct Databases {
    /// The facts database. It is disposable.
    pub facts: PathBuf,
    /// The identity database. It holds the annotations. `None` publishes the facts only.
    pub identity: Option<PathBuf>,
    /// Replace the project root of the databases when they hold another one.
    pub replace_root_set: bool,
    /// Record that the run refused lost input. A run that lost input is then refused.
    pub strict: bool,
}

impl Databases {
    /// The facts database at `facts`, with the identity database next to it.
    pub fn new(facts: impl Into<PathBuf>) -> Self {
        let facts = facts.into();
        Self {
            identity: Some(default_identity_path(&facts)),
            facts,
            replace_root_set: false,
            strict: false,
        }
    }
}

/// What one publish did.
#[derive(Clone, Debug)]
pub struct Published {
    /// The id of the revision that holds the facts.
    pub revision: i64,
    /// The facts database held these facts already, so it kept its revision.
    pub skipped: bool,
    /// What the binding did. `None` for a publish without an identity database.
    pub bind: Option<BindReport>,
}

impl Indexed {
    /// Bind the declarations of this run to the identity database, and store the facts.
    ///
    /// Each database belongs to one project root, and another root is refused. The binding
    /// commits first, while the facts database is locked. When the facts are not written after
    /// that, the next publish finds the store bound and binds nothing again.
    pub fn publish(&self, databases: &Databases) -> Result<Published, Error> {
        self.publish_with_ids(databases, &SystemIds)
    }

    /// [`Indexed::publish`] with a chosen source of ids.
    pub fn publish_with_ids(
        &self,
        databases: &Databases,
        ids: &dyn IdSource,
    ) -> Result<Published, Error> {
        let snapshot = self.snapshot();
        let scip = self.scip_bytes()?;
        let options = PublishOptions {
            strict: databases.strict,
            replace_root_set: databases.replace_root_set,
            scip_sha256: sha256_hex(scip),
            scip_size: scip.len() as u64,
        };
        let mut facts = FactsStore::open(&databases.facts)?;
        let (published, bind) = facts.publish_with(snapshot, &options, |digest, previous| {
            let Some(path) = &databases.identity else {
                return Ok(None);
            };
            let mut options =
                IdentityOptions::with_root_key(sha256_hex(snapshot.run.project_root.as_bytes()));
            options.replace_root_set = databases.replace_root_set;
            let mut identity = IdentityStore::open(path, &options)?;
            let mut options = BindOptions::new(digest);
            options.previous = previous;
            identity.bind(snapshot, &options, ids).map(Some)
        })?;
        Ok(Published {
            revision: published.revision,
            skipped: published.skipped,
            bind,
        })
    }
}
