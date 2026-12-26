//! The schema helpers of the identity store and the canonical facts store.

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, OpenFlags, TransactionBehavior};

use crate::error::StoreError;

pub(crate) const APPLICATION_ID: i32 = 0x5343_5059;
pub(crate) const FACTS_SCHEMA_VERSION: i32 = 2;
pub const SCHEMA_VERSION: i32 = FACTS_SCHEMA_VERSION;

pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn storage(error: rusqlite::Error) -> StoreError {
    StoreError::Storage(error.to_string())
}

pub(crate) fn enable_wal(db: &Connection) -> Result<(), StoreError> {
    let start = Instant::now();
    loop {
        match db.execute_batch("PRAGMA journal_mode=WAL;") {
            Err(error)
                if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && start.elapsed() < BUSY_TIMEOUT =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            result => return result.map_err(storage),
        }
    }
}

pub(crate) struct Header {
    pub application_id: i32,
    pub version: i32,
    pub has_tables: bool,
}

pub(crate) fn header(db: &Connection) -> Result<Header, StoreError> {
    db.query_row(
        "SELECT (SELECT application_id FROM pragma_application_id), \
         (SELECT user_version FROM pragma_user_version), \
         EXISTS(SELECT 1 FROM sqlite_master WHERE type='table')",
        [],
        |r| {
            Ok(Header {
                application_id: r.get(0)?,
                version: r.get(1)?,
                has_tables: r.get(2)?,
            })
        },
    )
    .map_err(storage)
}

/// The canonical facts schema. A facts database is disposable: its version is checked against
/// `FACTS_SCHEMA_VERSION` and a different version is dropped and rebuilt. The schema has no
/// legacy span-joined, bound, or graph-cache columns.
pub(crate) const FACTS_DDL: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE file (
  ix INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  pack TEXT,
  status TEXT NOT NULL,
  reason TEXT,
  sha256 TEXT,
  stale INTEGER NOT NULL DEFAULT 0,
  source TEXT
);
CREATE TABLE entity (
  id INTEGER PRIMARY KEY,
  key TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  container INTEGER REFERENCES entity(id),
  family TEXT NOT NULL,
  digests TEXT,
  symbol TEXT,
  declaration TEXT
);
-- A publish deletes every row, and the check of a foreign key reads the child column.
CREATE INDEX entity_container ON entity(container);
CREATE TABLE outside (
  id INTEGER PRIMARY KEY,
  key TEXT NOT NULL,
  kind TEXT NOT NULL,
  name TEXT NOT NULL
);
CREATE TABLE site (
  file_ix INTEGER NOT NULL REFERENCES file(ix),
  ordinal INTEGER NOT NULL,
  entity INTEGER NOT NULL REFERENCES entity(id),
  name_start INTEGER NOT NULL, name_end INTEGER NOT NULL,
  extent_start INTEGER NOT NULL, extent_end INTEGER NOT NULL,
  body_start INTEGER, body_end INTEGER,
  PRIMARY KEY (file_ix, ordinal)
) WITHOUT ROWID;
CREATE INDEX site_entity ON site(entity);
CREATE TABLE reference (
  file_ix INTEGER NOT NULL REFERENCES file(ix),
  ordinal INTEGER NOT NULL,
  start INTEGER NOT NULL, end INTEGER NOT NULL,
  role TEXT NOT NULL,
  outcome TEXT NOT NULL,
  route TEXT,
  PRIMARY KEY (file_ix, ordinal)
) WITHOUT ROWID;
CREATE TABLE relation (
  ordinal INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  from_end TEXT NOT NULL,
  to_outcome TEXT NOT NULL,
  file_ix INTEGER REFERENCES file(ix),
  start INTEGER, end INTEGER,
  state TEXT
);
CREATE INDEX relation_file ON relation(file_ix);
CREATE TABLE loss (
  ordinal INTEGER PRIMARY KEY,
  scope TEXT NOT NULL,
  path TEXT,
  reason TEXT NOT NULL
);
CREATE TABLE diagnostic (
  ordinal INTEGER PRIMARY KEY,
  severity TEXT NOT NULL,
  stage TEXT NOT NULL,
  file TEXT,
  start INTEGER, end INTEGER,
  code TEXT NOT NULL,
  message TEXT NOT NULL
);
";

/// Open or rebuild the canonical facts store. A different schema version drops the old file
/// content because the facts database is a disposable projection of the current fact set.
pub(crate) fn open_facts(path: &Path) -> Result<Connection, StoreError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| StoreError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut db = Connection::open(path).map_err(storage)?;
    db.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
    enable_wal(&db)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let found = header(&tx)?;
    if found.application_id != 0 && found.application_id != APPLICATION_ID {
        return Err(StoreError::Storage(
            "the file is not a Scippy facts store".into(),
        ));
    }
    if found.application_id == 0 && found.has_tables {
        return Err(StoreError::Storage(
            "the file is not a Scippy facts store: it has tables and no application id".into(),
        ));
    }
    // The metalayer database of the command line has the same application id and a higher
    // version. Only an older facts database is dropped.
    if found.version > FACTS_SCHEMA_VERSION {
        return Err(StoreError::Storage(format!(
            "the facts database has schema version {}, but this build writes version {FACTS_SCHEMA_VERSION}; use another file",
            found.version
        )));
    }
    if found.application_id == 0 || found.version != FACTS_SCHEMA_VERSION {
        tx.execute_batch(
            "DROP VIEW IF EXISTS support;
             DROP TABLE IF EXISTS diagnostic;
             DROP TABLE IF EXISTS loss;
             DROP TABLE IF EXISTS relation;
             DROP TABLE IF EXISTS reference;
             DROP TABLE IF EXISTS site;
             DROP TABLE IF EXISTS outside;
             DROP TABLE IF EXISTS entity;
             DROP TABLE IF EXISTS file;
             DROP TABLE IF EXISTS meta;",
        )
        .map_err(storage)?;
        tx.execute_batch(FACTS_DDL).map_err(storage)?;
        tx.execute_batch(&format!(
            "PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version={FACTS_SCHEMA_VERSION};"
        ))
        .map_err(storage)?;
    }
    tx.commit().map_err(storage)?;
    Ok(db)
}

pub(crate) fn open_read_only(path: &Path) -> Result<Connection, StoreError> {
    let db =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(storage)?;
    db.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
    let found = header(&db)?;
    if found.application_id != APPLICATION_ID || found.version != FACTS_SCHEMA_VERSION {
        return Err(StoreError::Storage(
            "the facts database has a different schema version; rebuild it".into(),
        ));
    }
    Ok(db)
}
