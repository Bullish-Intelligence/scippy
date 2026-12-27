//! The facts database: one published [`Snapshot`] and its revision.
//!
//! The database is disposable. A run makes it again, and a file with another format version is
//! dropped and rebuilt. Each value of the snapshot is one row with its JSON text. A reader loads
//! the snapshot and asks it: see [`Facts`].

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use scippy_model::{FileFacts, Reference, Site, Snapshot};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::error::StoreError;
use crate::identity::PreviousFiles;
use crate::query::Facts;
use crate::schema::{Format, OtherVersion, storage};

/// The format version of the facts database.
pub const FACTS_VERSION: i32 = 20;

const FORMAT: Format = Format {
    // The bytes spell "SCPY".
    application_id: 0x5343_5059,
    version: FACTS_VERSION,
    name: "facts database",
    advice: "run `scippy index` to rebuild it",
    tables: "
-- The one published revision. The id grows with each publish and is never used again.
CREATE TABLE revision (
  id INTEGER PRIMARY KEY,
  digest TEXT NOT NULL,
  project_root TEXT NOT NULL,
  strict INTEGER NOT NULL CHECK (strict IN (0,1)),
  scip_sha256 TEXT NOT NULL,
  scip_size INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);
-- The parts of the snapshot that are one value each: run, losses, and diagnostics.
CREATE TABLE part (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
-- `value` is the file without its references and sites. `facts` holds these two lists.
CREATE TABLE file (
  ix INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  status TEXT NOT NULL,
  sha256 TEXT,
  value TEXT NOT NULL,
  facts TEXT NOT NULL
);
CREATE TABLE entity (ix INTEGER PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE outside (ix INTEGER PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE edge (ix INTEGER PRIMARY KEY, value TEXT NOT NULL);
",
    other_version: OtherVersion::Rebuild,
};

/// What a publish records beside the snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishOptions {
    /// The run refused lost input. A publish with lost input and this flag is refused.
    pub strict: bool,
    /// Replace the facts of another project root.
    pub replace_root_set: bool,
    /// The SHA-256 and the size of the SCIP file of the run.
    pub scip_sha256: String,
    pub scip_size: u64,
}

/// One published revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub id: i64,
    /// The [`snapshot_digest`] of the facts.
    pub digest: String,
    pub strict: bool,
    pub scip_sha256: String,
    pub scip_size: u64,
    pub created_at: String,
}

/// What a publish committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublishedFacts {
    /// The id of the revision that holds the facts.
    pub revision: i64,
    /// The stored revision held the same facts, so the publish kept it.
    pub skipped: bool,
}

/// The rows of a snapshot. They are the input of its digest and what a publish writes.
struct Rows<'a> {
    snapshot: &'a Snapshot,
    parts: [(&'static str, String); 3],
    files: Vec<(String, String)>,
    entities: Vec<String>,
    outside: Vec<String>,
    edges: Vec<String>,
}

fn json(value: &impl Serialize) -> Result<String, StoreError> {
    serde_json::to_string(value)
        .map_err(|e| StoreError::Storage(format!("cannot write a fact as JSON: {e}")))
}

fn value<T: DeserializeOwned>(text: &str) -> Result<T, StoreError> {
    serde_json::from_str(text)
        .map_err(|e| StoreError::Storage(format!("a stored fact does not read: {e}")))
}

fn list<T: Serialize>(items: &[T]) -> Result<Vec<String>, StoreError> {
    items.iter().map(json).collect()
}

impl<'a> Rows<'a> {
    fn new(snapshot: &'a Snapshot) -> Result<Self, StoreError> {
        // The pattern has no `..`: a new field of the snapshot stops the build here.
        let Snapshot {
            run,
            files,
            entities,
            outside,
            edges,
            losses,
            diagnostics,
        } = snapshot;
        Ok(Self {
            snapshot,
            parts: [
                ("diagnostics", json(diagnostics)?),
                ("losses", json(losses)?),
                ("run", json(run)?),
            ],
            files: files
                .iter()
                .map(|file| {
                    let head = FileFacts {
                        path: file.path.clone(),
                        status: file.status,
                        pack: file.pack.clone(),
                        language: file.language.clone(),
                        sha256: file.sha256.clone(),
                        size: file.size,
                        stale: file.stale,
                        references: Vec::new(),
                        sites: Vec::new(),
                    };
                    Ok((json(&head)?, json(&(&file.references, &file.sites))?))
                })
                .collect::<Result<_, StoreError>>()?,
            entities: list(entities)?,
            outside: list(outside)?,
            edges: list(edges)?,
        })
    }

    fn digest(&self) -> String {
        // The rows go into the hash one by one: a joined text would be a second copy of them all.
        let mut hash = Sha256::new();
        // A new line ends each row. JSON text holds none. A name starts each table.
        let mut table = |name: &str, rows: &mut dyn Iterator<Item = &String>| {
            hash.update(name);
            hash.update("\n");
            for row in rows {
                hash.update(row);
                hash.update("\n");
            }
        };
        for (name, value) in &self.parts {
            table(name, &mut std::iter::once(value));
        }
        table("file", &mut self.files.iter().flat_map(|(a, b)| [a, b]));
        table("entity", &mut self.entities.iter());
        table("outside", &mut self.outside.iter());
        table("edge", &mut self.edges.iter());
        format!("{:x}", hash.finalize())
    }

    /// Replace the stored rows.
    fn write(&self, tx: &Transaction<'_>) -> Result<(), StoreError> {
        let insert = |sql: &str, rows: &[String]| -> Result<(), StoreError> {
            let mut st = tx.prepare(sql).map_err(storage)?;
            for (ix, row) in rows.iter().enumerate() {
                st.execute(params![ix as i64, row]).map_err(storage)?;
            }
            Ok(())
        };
        tx.execute_batch(
            "DELETE FROM part; DELETE FROM file; DELETE FROM entity; DELETE FROM outside;
             DELETE FROM edge;",
        )
        .map_err(storage)?;
        for (name, value) in &self.parts {
            tx.execute(
                "INSERT INTO part (name, value) VALUES (?1, ?2)",
                params![name, value],
            )
            .map_err(storage)?;
        }
        let mut st = tx
            .prepare(
                "INSERT INTO file (ix, path, status, sha256, value, facts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(storage)?;
        for (ix, (file, (value, facts))) in self.snapshot.files.iter().zip(&self.files).enumerate()
        {
            st.execute(params![
                ix as i64,
                file.path.as_str(),
                file.status.code(),
                file.sha256,
                value,
                facts
            ])
            .map_err(storage)?;
        }
        insert(
            "INSERT INTO entity (ix, value) VALUES (?1, ?2)",
            &self.entities,
        )?;
        insert(
            "INSERT INTO outside (ix, value) VALUES (?1, ?2)",
            &self.outside,
        )?;
        insert("INSERT INTO edge (ix, value) VALUES (?1, ?2)", &self.edges)
    }
}

/// The digest of a canonical snapshot. Equal facts have an equal digest.
pub fn snapshot_digest(snapshot: &Snapshot) -> Result<String, StoreError> {
    Ok(Rows::new(snapshot)?.digest())
}

/// The facts database. It holds one published snapshot.
pub struct FactsStore {
    db: Connection,
}

impl FactsStore {
    /// Open the database for writing. Create it, or rebuild one with another format version.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Ok(Self {
            db: FORMAT.open(path.as_ref())?,
        })
    }

    /// Open the database for reading. It never writes, creates, or rebuilds the file.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Ok(Self {
            db: FORMAT.open_read_only(path.as_ref())?,
        })
    }

    /// Replace the stored facts with `snapshot`, which must be canonical. A publish of the facts
    /// that are stored keeps the revision.
    pub fn publish(
        &mut self,
        snapshot: &Snapshot,
        options: &PublishOptions,
    ) -> Result<PublishedFacts, StoreError> {
        self.publish_with(snapshot, options, |_, _| Ok(()))
            .map(|(published, ())| published)
    }

    /// [`FactsStore::publish`], with work that must succeed before the facts commit.
    ///
    /// `before_commit` gets the digest of the facts and the files of the revision that the
    /// publish replaces. It runs under the write lock, so two publishes take turns.
    pub fn publish_with<T>(
        &mut self,
        snapshot: &Snapshot,
        options: &PublishOptions,
        before_commit: impl FnOnce(&str, Option<PreviousFiles>) -> Result<T, StoreError>,
    ) -> Result<(PublishedFacts, T), StoreError> {
        if options.strict && !snapshot.input_complete() {
            return Err(StoreError::Incomplete);
        }
        let rows = Rows::new(snapshot)?;
        let digest = rows.digest();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let stored = read_revision(&tx)?;
        let mut previous = None;
        if let Some((revision, project_root)) = &stored {
            if *project_root != snapshot.run.project_root && !options.replace_root_set {
                return Err(StoreError::RootSetMismatch {
                    stored: project_root.clone(),
                    requested: snapshot.run.project_root.clone(),
                });
            }
            previous = Some(PreviousFiles {
                input_digest: revision.digest.clone(),
                files: read_hashes(&tx)?,
            });
        }
        let kept = stored.as_ref().map(|(r, _)| r).filter(|r| {
            r.digest == digest
                && r.strict == options.strict
                && r.scip_sha256 == options.scip_sha256
                && r.scip_size == options.scip_size
        });
        let published = match kept {
            Some(revision) => PublishedFacts {
                revision: revision.id,
                skipped: true,
            },
            None => {
                let id = stored.as_ref().map_or(1, |(r, _)| r.id + 1);
                rows.write(&tx)?;
                tx.execute("DELETE FROM revision", []).map_err(storage)?;
                tx.execute(
                    "INSERT INTO revision (id, digest, project_root, strict, scip_sha256, scip_size)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        id,
                        digest,
                        snapshot.run.project_root,
                        options.strict,
                        options.scip_sha256,
                        options.scip_size
                    ],
                )
                .map_err(storage)?;
                PublishedFacts {
                    revision: id,
                    skipped: false,
                }
            }
        };
        let done = before_commit(&digest, previous)?;
        tx.commit().map_err(storage)?;
        Ok((published, done))
    }

    /// Read the published revision. `None` when nothing is published.
    pub fn read(&mut self) -> Result<Option<Facts>, StoreError> {
        // One transaction, so a publish of another process cannot change the facts between
        // two tables.
        let tx = self.db.transaction().map_err(storage)?;
        let Some((revision, _)) = read_revision(&tx)? else {
            return Ok(None);
        };
        let part = |name: &str| texts(&tx, "SELECT value FROM part WHERE name = ?1", [name]);
        let table = |sql: &str| texts(&tx, sql, []);
        let (run, losses, diagnostics) = (part("run")?, part("losses")?, part("diagnostics")?);
        let heads = table("SELECT value FROM file ORDER BY ix")?;
        let facts = table("SELECT facts FROM file ORDER BY ix")?;
        let entities = table("SELECT value FROM entity ORDER BY ix")?;
        let outside = table("SELECT value FROM outside ORDER BY ix")?;
        let edges = table("SELECT value FROM edge ORDER BY ix")?;
        let mut files: Vec<FileFacts> = values(&heads)?;
        let facts: Vec<(Vec<Reference>, Vec<Site>)> = values(&facts)?;
        for (file, (references, sites)) in files.iter_mut().zip(facts) {
            file.references = references;
            file.sites = sites;
        }
        let snapshot = Snapshot {
            run: one(&run)?,
            files,
            entities: values(&entities)?,
            outside: values(&outside)?,
            edges: values(&edges)?,
            losses: one(&losses)?,
            diagnostics: one(&diagnostics)?,
        };
        Ok(Some(Facts { revision, snapshot }))
    }
}

/// The text of each row of a query.
fn texts(
    tx: &Transaction<'_>,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<String>, StoreError> {
    tx.prepare(sql)
        .and_then(|mut st| st.query_map(params, |r| r.get(0))?.collect())
        .map_err(storage)
}

/// The value of a query with one row.
fn one<T: DeserializeOwned>(rows: &[String]) -> Result<T, StoreError> {
    value(rows.first().map_or("", String::as_str))
}

/// The value of each row.
fn values<T: DeserializeOwned>(rows: &[String]) -> Result<Vec<T>, StoreError> {
    rows.iter().map(|row| value(row)).collect()
}

/// The stored revision and its project root.
fn read_revision(tx: &Transaction<'_>) -> Result<Option<(Revision, String)>, StoreError> {
    tx.query_row(
        "SELECT id, digest, strict, scip_sha256, scip_size, created_at, project_root FROM revision",
        [],
        |r| {
            Ok((
                Revision {
                    id: r.get(0)?,
                    digest: r.get(1)?,
                    strict: r.get(2)?,
                    scip_sha256: r.get(3)?,
                    scip_size: r.get(4)?,
                    created_at: r.get(5)?,
                },
                r.get(6)?,
            ))
        },
    )
    .optional()
    .map_err(storage)
}

/// The path and the hash of each indexed file.
fn read_hashes(
    tx: &Transaction<'_>,
) -> Result<std::collections::BTreeMap<String, String>, StoreError> {
    tx.prepare("SELECT path, sha256 FROM file WHERE status = 'indexed' AND sha256 IS NOT NULL")
        .and_then(|mut st| {
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()
        })
        .map_err(storage)
}
