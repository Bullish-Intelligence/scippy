//! The facts SQLite projection of the canonical snapshot.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use scippy_model::{Code, EntityId, FileIx, FileStatus, Outcome, RelationEnd, Snapshot};
use std::io::{BufWriter, Write};

use sha2::{Digest, Sha256};

use crate::error::StoreError;
use crate::identity::PreviousFiles;
use crate::schema::{self, open_read_only, storage};

/// What a publish committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedSnapshot {
    pub revision: String,
    pub skipped: bool,
}

/// The digest of a canonical snapshot: the revision that a facts database records for it.
pub fn snapshot_digest(snapshot: &Snapshot) -> String {
    let mut hasher = BufWriter::new(HashWriter(Sha256::new()));
    let written = serde_json::to_writer(&mut hasher, snapshot);
    debug_assert!(written.is_ok(), "a snapshot always serializes");
    let hasher = match hasher.into_inner() {
        Ok(writer) => writer.0,
        Err(_) => unreachable!("a hasher never fails a write"),
    };
    hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            use std::fmt::Write;
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// Feed serialized bytes to the hasher without a copy of the whole text.
struct HashWriter(Sha256);

impl Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The canonical facts database. One database holds one published snapshot.
pub struct FactsStore {
    db: Connection,
}

impl FactsStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Ok(Self {
            db: schema::open_facts(path.as_ref())?,
        })
    }

    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Ok(Self {
            db: open_read_only(path.as_ref())?,
        })
    }

    /// Replace the stored facts with `snapshot`. The snapshot is canonicalized first, so two
    /// allocation orders publish the same bytes and revision.
    pub fn publish(&mut self, snapshot: &Snapshot) -> Result<PublishedSnapshot, StoreError> {
        let mut snapshot = snapshot.clone();
        snapshot.canonicalize();
        let revision = snapshot_digest(&snapshot);
        self.publish_canonical(&snapshot, revision)
    }

    /// [`FactsStore::publish`] for a snapshot that is canonical already, with its
    /// [`snapshot_digest`].
    pub fn publish_canonical(
        &mut self,
        snapshot: &Snapshot,
        revision: String,
    ) -> Result<PublishedSnapshot, StoreError> {
        let previous: Option<String> = self
            .db
            .query_row("SELECT value FROM meta WHERE key = 'revision'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(storage)?;
        if previous.as_deref() == Some(revision.as_str()) {
            return Ok(PublishedSnapshot {
                revision,
                skipped: true,
            });
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        write_snapshot(&tx, snapshot, &revision)?;
        tx.commit().map_err(storage)?;
        Ok(PublishedSnapshot {
            revision,
            skipped: false,
        })
    }

    pub fn snapshot(&mut self) -> Result<Option<Snapshot>, StoreError> {
        let Some(revision): Option<String> = self
            .db
            .query_row("SELECT value FROM meta WHERE key = 'revision'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(storage)?
        else {
            return Ok(None);
        };
        read_snapshot(&self.db, revision).map(Some)
    }

    pub fn revision(&self) -> Result<Option<String>, StoreError> {
        self.db
            .query_row("SELECT value FROM meta WHERE key = 'revision'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(storage)
    }

    /// The revision of the stored facts and the hash of each indexed file. A rebinding reads
    /// them to pair a renamed file.
    pub fn previous_files(&self) -> Result<Option<PreviousFiles>, StoreError> {
        let Some(input_digest) = self.revision()? else {
            return Ok(None);
        };
        let mut st = self
            .db
            .prepare(
                "SELECT path, sha256 FROM file WHERE status = 'indexed' AND sha256 IS NOT NULL",
            )
            .map_err(storage)?;
        let files = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(storage)?
            .collect::<Result<_, _>>()
            .map_err(storage)?;
        Ok(Some(PreviousFiles {
            input_digest,
            files,
        }))
    }

    /// Export the stored snapshot as JSON.
    pub fn export_json(&mut self) -> Result<serde_json::Value, StoreError> {
        let snapshot = self.snapshot()?.unwrap_or_else(empty_snapshot);
        serde_json::to_value(snapshot)
            .map_err(|e| StoreError::Storage(format!("cannot serialize facts: {e}")))
    }
}

fn empty_snapshot() -> Snapshot {
    Snapshot {
        run: scippy_model::RunInfo {
            tool_version: env!("CARGO_PKG_VERSION").to_owned(),
            project_root: String::new(),
            options: String::new(),
        },
        units: Vec::new(),
        files: Vec::new(),
        entities: Vec::new(),
        outside: Vec::new(),
        relations: Vec::new(),
        losses: Vec::new(),
        diagnostics: Vec::new(),
    }
}

fn write_snapshot(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    revision: &str,
) -> Result<(), StoreError> {
    // An entity can come before its container, as a Rust parameter does before its function.
    // The commit checks the foreign keys.
    tx.execute_batch("PRAGMA defer_foreign_keys=ON;")
        .map_err(storage)?;
    for table in [
        "diagnostic",
        "loss",
        "relation",
        "reference",
        "site",
        "outside",
        "entity",
        "file",
        "meta",
    ] {
        tx.execute(&format!("DELETE FROM {table}"), [])
            .map_err(storage)?;
    }
    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('revision', ?1), ('run', ?2)",
        params![
            revision,
            serde_json::to_string(&snapshot.run).unwrap_or_default()
        ],
    )
    .map_err(storage)?;
    let units = serde_json::to_string(&snapshot.units).unwrap_or_default();
    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('units', ?1)",
        [units],
    )
    .map_err(storage)?;
    // Files first, then entities, then the rows that reference both.
    for (ix, file) in snapshot.files.iter().enumerate() {
        let (status, reason) = match &file.status {
            FileStatus::Indexed { repaired, partial } => (
                "indexed",
                Some(format!("repaired={repaired};partial={partial}")),
            ),
            FileStatus::Lost(reason) => ("lost", Some(reason.code().to_owned())),
        };
        tx.execute(
            "INSERT INTO file (ix, path, pack, status, reason, sha256, stale, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ix as i64,
                file.path.as_str(),
                file.pack,
                status,
                reason,
                file.sha256,
                file.stale as i64,
                file.source.as_deref()
            ],
        )
        .map_err(storage)?;
    }
    for (id, entity) in snapshot.entities.iter().enumerate() {
        tx.execute(
            "INSERT INTO entity (id, key, kind, name, container, family, digests, symbol,
             declaration) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id as i64,
                serde_json::to_string(&entity.key).unwrap_or_default(),
                serde_json::to_string(&entity.kind).unwrap_or_default(),
                entity.name,
                entity.container.map(|c| c.0 as i64),
                entity.family.as_str(),
                entity
                    .digests
                    .as_ref()
                    .map(|d| serde_json::to_string(d).unwrap_or_default()),
                entity.symbol,
                entity
                    .declaration
                    .as_ref()
                    .map(|d| serde_json::to_string(d).unwrap_or_default())
            ],
        )
        .map_err(storage)?;
    }
    for (ix, file) in snapshot.files.iter().enumerate() {
        for (ordinal, site) in file.sites.iter().enumerate() {
            tx.execute(
                "INSERT INTO site (file_ix, ordinal, entity, name_start, name_end,
                 extent_start, extent_end, body_start, body_end)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    ix as i64,
                    ordinal as i64,
                    site.entity.0 as i64,
                    site.name.start,
                    site.name.end,
                    site.extent.start,
                    site.extent.end,
                    site.body.map(|b| b.start),
                    site.body.map(|b| b.end)
                ],
            )
            .map_err(storage)?;
        }
        for (ordinal, reference) in file.references.iter().enumerate() {
            let outcome = serde_json::to_string(&reference.outcome).unwrap_or_default();
            tx.execute(
                "INSERT INTO reference (file_ix, ordinal, start, end, role, outcome, route)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    ix as i64,
                    ordinal as i64,
                    reference.span.start,
                    reference.span.end,
                    reference.role.code(),
                    outcome,
                    reference.route.as_ref().map(Code::as_str)
                ],
            )
            .map_err(storage)?;
        }
    }
    for (id, outside) in snapshot.outside.iter().enumerate() {
        tx.execute(
            "INSERT INTO outside (id, key, kind, name) VALUES (?1, ?2, ?3, ?4)",
            params![
                id as i64,
                outside.key,
                serde_json::to_string(&outside.kind).unwrap_or_default(),
                outside.name
            ],
        )
        .map_err(storage)?;
    }
    for (ordinal, relation) in snapshot.relations.iter().enumerate() {
        tx.execute(
            "INSERT INTO relation (ordinal, kind, from_end, to_outcome, file_ix, start, end, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ordinal as i64,
                serde_json::to_string(&relation.kind).unwrap_or_default(),
                serde_json::to_string(&relation.from).unwrap_or_default(),
                serde_json::to_string(&relation.to).unwrap_or_default(),
                relation.at.map(|(f, _)| f.0 as i64),
                relation.at.map(|(_, s)| s.start),
                relation.at.map(|(_, s)| s.end),
                relation.state.as_ref().map(Code::as_str)
            ],
        )
        .map_err(storage)?;
    }
    for (ordinal, loss) in snapshot.losses.iter().enumerate() {
        let (scope, path) = match &loss.scope {
            scippy_model::LossScope::Path(path) => ("path", Some(path.as_str())),
            scippy_model::LossScope::Run => ("run", None),
        };
        tx.execute(
            "INSERT INTO loss (ordinal, scope, path, reason) VALUES (?1, ?2, ?3, ?4)",
            params![ordinal as i64, scope, path, loss.reason.code()],
        )
        .map_err(storage)?;
    }
    for (ordinal, diagnostic) in snapshot.diagnostics.iter().enumerate() {
        tx.execute(
            "INSERT INTO diagnostic (ordinal, severity, stage, file, start, end, code, message)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ordinal as i64,
                format!("{:?}", diagnostic.severity),
                format!("{:?}", diagnostic.stage),
                diagnostic.file,
                diagnostic.range.map(|r| r.0),
                diagnostic.range.map(|r| r.1),
                diagnostic.code,
                diagnostic.message
            ],
        )
        .map_err(storage)?;
    }
    let _ = (
        SystemTime::now(),
        UNIX_EPOCH,
        EntityId(0),
        FileIx(0),
        RelationEnd::File(FileIx(0)),
        Outcome::unresolved("none"),
    );
    Ok(())
}

fn read_snapshot(db: &Connection, _revision: String) -> Result<Snapshot, StoreError> {
    let run: String = db
        .query_row("SELECT value FROM meta WHERE key = 'run'", [], |r| r.get(0))
        .map_err(storage)?;
    let units: String = db
        .query_row("SELECT value FROM meta WHERE key = 'units'", [], |r| {
            r.get(0)
        })
        .map_err(storage)?;
    let mut snapshot = empty_snapshot();
    snapshot.run = serde_json::from_str(&run)
        .map_err(|e| StoreError::Storage(format!("bad run record: {e}")))?;
    snapshot.units = serde_json::from_str(&units)
        .map_err(|e| StoreError::Storage(format!("bad units record: {e}")))?;
    // Rebuild the snapshot from the canonical tables. Lost file reasons are preserved by code.
    let mut files = Vec::new();
    {
        let mut stmt = db
            .prepare("SELECT ix, path, pack, status, reason, sha256, stale, source FROM file ORDER BY ix")
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (ix, path, pack, status, reason, sha256, stale, source) = row.map_err(storage)?;
            let path = scippy_model::ProjectRelativePath::new(&path)
                .map_err(|e| StoreError::Storage(e.to_string()))?;
            let status = if status == "indexed" {
                let repaired = reason
                    .as_deref()
                    .is_some_and(|r| r.contains("repaired=true"));
                let partial = reason
                    .as_deref()
                    .is_some_and(|r| r.contains("partial=true"));
                FileStatus::Indexed { repaired, partial }
            } else {
                let reason = reason
                    .as_deref()
                    .and_then(scippy_model::LossReason::from_code)
                    .unwrap_or(scippy_model::LossReason::UnclassifiedError);
                FileStatus::Lost(reason)
            };
            files.push((
                ix,
                scippy_model::FileFacts {
                    path,
                    pack,
                    status,
                    sha256,
                    source: source.map(Into::into),
                    stale: stale != 0,
                    references: Vec::new(),
                    sites: Vec::new(),
                },
            ));
        }
    }
    let mut entities = Vec::new();
    {
        let mut stmt = db
            .prepare(
                "SELECT id, key, kind, name, container, family, digests, symbol, declaration
                 FROM entity ORDER BY id",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            })
            .map_err(storage)?;
        let mut slots = std::collections::BTreeMap::new();
        for row in rows {
            let (id, key, kind, name, container, family, digests, symbol, declaration) =
                row.map_err(storage)?;
            slots.insert(
                id,
                (
                    key,
                    kind,
                    name,
                    container,
                    family,
                    digests,
                    symbol,
                    declaration,
                ),
            );
        }
        for id in 0..slots.len() as i64 {
            let (key, kind, name, container, family, digests, symbol, declaration) = slots
                .remove(&id)
                .ok_or_else(|| StoreError::Storage("missing entity row".into()))?;
            entities.push(scippy_model::Entity {
                key: serde_json::from_str(&key)
                    .map_err(|e| StoreError::Storage(format!("bad entity key: {e}")))?,
                kind: serde_json::from_str(&kind)
                    .map_err(|e| StoreError::Storage(format!("bad entity kind: {e}")))?,
                name,
                container: container.map(|c| EntityId(c as u32)),
                digests: digests
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|e| StoreError::Storage(format!("bad digests: {e}")))?,
                family: family.into(),
                symbol,
                declaration: declaration
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|e| StoreError::Storage(format!("bad declaration: {e}")))?,
            });
        }
    }
    let mut outside = Vec::new();
    {
        let mut stmt = db
            .prepare("SELECT key, kind, name FROM outside ORDER BY id")
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (key, kind, name) = row.map_err(storage)?;
            outside.push(scippy_model::OutsideEntity {
                key,
                kind: serde_json::from_str(&kind)
                    .map_err(|e| StoreError::Storage(format!("bad outside kind: {e}")))?,
                name,
            });
        }
    }
    for (ix, mut file) in files {
        {
            let mut stmt = db
                .prepare(
                    "SELECT entity, name_start, name_end, extent_start, extent_end, body_start, body_end
                     FROM site WHERE file_ix = ?1 ORDER BY ordinal",
                )
                .map_err(storage)?;
            let rows = stmt
                .query_map([ix], |r| {
                    Ok(scippy_model::Site {
                        entity: EntityId(r.get::<_, i64>(0)? as u32),
                        name: scippy_model::FactSpan::new(r.get(1)?, r.get(2)?),
                        extent: scippy_model::FactSpan::new(r.get(3)?, r.get(4)?),
                        body: match (r.get::<_, Option<u32>>(5)?, r.get::<_, Option<u32>>(6)?) {
                            (Some(a), Some(b)) => Some(scippy_model::FactSpan::new(a, b)),
                            _ => None,
                        },
                    })
                })
                .map_err(storage)?;
            for site in rows {
                file.sites.push(site.map_err(storage)?);
            }
        }
        {
            let mut stmt = db
                .prepare(
                    "SELECT start, end, role, outcome, route FROM reference
                     WHERE file_ix = ?1 ORDER BY ordinal",
                )
                .map_err(storage)?;
            let rows = stmt
                .query_map([ix], |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                })
                .map_err(storage)?;
            for row in rows {
                let (start, end, role, outcome, route) = row.map_err(storage)?;
                let role = match role.as_str() {
                    "definition" => scippy_model::Role::Definition,
                    "import" => scippy_model::Role::Import,
                    "read" => scippy_model::Role::ReadAccess,
                    _ => scippy_model::Role::Reference,
                };
                file.references.push(scippy_model::Reference {
                    span: scippy_model::FactSpan::new(start, end),
                    role,
                    outcome: serde_json::from_str(&outcome)
                        .map_err(|e| StoreError::Storage(format!("bad outcome: {e}")))?,
                    route: route.map(Into::into),
                });
            }
        }
        snapshot.files.push(file);
    }
    snapshot.entities = entities;
    snapshot.outside = outside;
    // Relations, losses, and diagnostics.
    {
        let mut stmt = db
            .prepare("SELECT kind, from_end, to_outcome, file_ix, start, end, state FROM relation ORDER BY ordinal")
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<u32>>(4)?,
                    r.get::<_, Option<u32>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (kind, from, to, file_ix, start, end, state) = row.map_err(storage)?;
            snapshot.relations.push(scippy_model::Relation {
                kind: serde_json::from_str(&kind)
                    .map_err(|e| StoreError::Storage(format!("bad relation kind: {e}")))?,
                from: serde_json::from_str(&from)
                    .map_err(|e| StoreError::Storage(format!("bad relation from: {e}")))?,
                to: serde_json::from_str(&to)
                    .map_err(|e| StoreError::Storage(format!("bad relation to: {e}")))?,
                at: match (file_ix, start, end) {
                    (Some(f), Some(s), Some(e)) => {
                        Some((FileIx(f as u32), scippy_model::FactSpan::new(s, e)))
                    }
                    _ => None,
                },
                state: state.map(Into::into),
            });
        }
    }
    {
        let mut stmt = db
            .prepare("SELECT scope, path, reason FROM loss ORDER BY ordinal")
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (scope, path, reason) = row.map_err(storage)?;
            let reason = scippy_model::LossReason::from_code(&reason)
                .unwrap_or(scippy_model::LossReason::UnclassifiedError);
            let loss = if scope == "path" {
                let path = path.unwrap_or_default();
                scippy_model::InputLoss::at_text(&path, reason)
            } else {
                scippy_model::InputLoss::run(reason)
            };
            snapshot.losses.push(loss);
        }
    }
    {
        let mut stmt = db
            .prepare("SELECT severity, stage, file, start, end, code, message FROM diagnostic ORDER BY ordinal")
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<u32>>(3)?,
                    r.get::<_, Option<u32>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (severity, stage, file, start, end, code, message) = row.map_err(storage)?;
            let severity = match severity.as_str() {
                "Error" => scippy_model::Severity::Error,
                "Warning" => scippy_model::Severity::Warning,
                _ => scippy_model::Severity::Info,
            };
            let stage = match stage.as_str() {
                "Discover" => scippy_model::Stage::Discover,
                "Parse" => scippy_model::Stage::Parse,
                "Extract" => scippy_model::Stage::Extract,
                "Bind" => scippy_model::Stage::Bind,
                "Reconcile" => scippy_model::Stage::Reconcile,
                "Identity" => scippy_model::Stage::Identity,
                _ => scippy_model::Stage::Emit,
            };
            snapshot.diagnostics.push(scippy_model::AnalysisDiagnostic {
                severity,
                stage,
                file,
                range: match (start, end) {
                    (Some(a), Some(b)) => Some((a, b)),
                    _ => None,
                },
                code,
                message,
            });
        }
    }
    Ok(snapshot)
}
