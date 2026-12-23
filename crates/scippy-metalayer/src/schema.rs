//! The tables, the views, and the version of the database.

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use scippy_core::ScippyError;

/// Marks a database file as a Scippy read model. The bytes spell "SCPY".
pub(crate) const APPLICATION_ID: i32 = 0x5343_5059;
/// The storage format version that this code reads and writes.
pub const SCHEMA_VERSION: i32 = 17;
/// The SHA-256 of `DDL` for each version that shipped, oldest first. The last entry is the
/// current version. A change of `DDL` needs a new entry with a higher `SCHEMA_VERSION`: the
/// test `the_ddl_hash_follows_the_version` fails otherwise. Never edit an old entry.
#[cfg(test)]
pub(crate) const DDL_HISTORY: &[(i32, &str)] = &[
    (
        7,
        "628c3a98261c0f3fe65869d75dd9133ab882663d9660614bc742c3f196a0386a",
    ),
    (
        8,
        "9700c08e00268552fa6c38b14c4f632567ae9d7ebd7d8acc1ab6cbb26d7497e7",
    ),
    (
        9,
        "aef21da97b62fe2d79dc80a297ca1148025db9e4c88f587c44aecb6bd4a57705",
    ),
    (
        10,
        "bca1e138e06926cd1f83f0359033a03616975662ec71d81baeae7e7b61d0f4fe",
    ),
    (
        11,
        "45e312c2ee6660562865f8e5c22971cb091bf263805190293e40b043cb6cb5b3",
    ),
    (
        12,
        "0e67f4635bce9077329bafb04daa5681949f8d67663f680135893e548e620a4e",
    ),
    (
        13,
        "31ec36743dc0fec04116d0bbd0dbce931f326fc3e218226fa25cbaecd7e76c70",
    ),
    (
        14,
        "5d8d38af025fa59f6fff48971dd6aa274399fdfd7526f639e107e85a5b8102c2",
    ),
    (
        15,
        "3347b921a0fbe0ff979574b0e87d7ea17d3785627eda69fca643ac9f30a96650",
    ),
    (
        16,
        "79a47162123c6401ec06a8ed66c1389a077eccadea0b2c328b9b987b8c2c9b68",
    ),
    (
        17,
        "ae6f156540b4b9ed6706191b555b85858f86326ba8867e58a9dde40eec7d3831",
    ),
];

/// The tables and views. The design is in `METALAYER_SCHEMA.md`, section 3.
pub(crate) const DDL: &str = "
CREATE TABLE root_set (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  key TEXT NOT NULL,
  project_root TEXT NOT NULL
);
CREATE TABLE root_member (
  path TEXT NOT NULL PRIMARY KEY
) WITHOUT ROWID;

CREATE TABLE revision (
  id INTEGER PRIMARY KEY,
  input_digest TEXT NOT NULL,
  -- The digest of everything that the publish wrote. An equal key means an equal publish.
  publish_key TEXT NOT NULL,
  tool_version TEXT NOT NULL,
  position_encoding TEXT NOT NULL CHECK (position_encoding = 'utf8-byte'),
  input_complete INTEGER NOT NULL CHECK (input_complete IN (0,1)),
  analysis_exact INTEGER NOT NULL CHECK (analysis_exact IN (0,1)),
  strict INTEGER NOT NULL CHECK (strict IN (0,1)),
  project_root_only INTEGER NOT NULL CHECK (project_root_only IN (0,1)),
  roots_links_only INTEGER NOT NULL CHECK (roots_links_only IN (0,1)),
  scip_sha256 TEXT NOT NULL, scip_size INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  -- A strict revision lost no input. `Strictness::check` decides this before the publish. The
  -- constraint is the backstop for a caller that skips the check.
  CHECK (strict = 0 OR input_complete = 1)
);

-- A support file that the run read, such as `pyproject.toml`. It is not a source file.
-- `sha256` is NULL when the file did not exist at the start of the run.
CREATE TABLE support_input (
  path TEXT PRIMARY KEY,
  real_path TEXT,
  sha256 TEXT
) WITHOUT ROWID;

CREATE TABLE file (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL,
  pack TEXT, language TEXT,
  status TEXT NOT NULL CHECK (status IN ('indexed','skipped','failed','shadowed')),
  reason TEXT,
  sha256 TEXT, size INTEGER,
  real_path TEXT,
  stale INTEGER NOT NULL DEFAULT 0 CHECK (stale IN (0,1)),
  -- The digest of all that the snapshot says about this file: this row, its document, its
  -- references, and its edges. An incremental publish keeps the rows of a file whose digest
  -- did not change.
  digest TEXT NOT NULL,
  UNIQUE (path),
  CHECK ((status = 'indexed') = (reason IS NULL))
);

CREATE TABLE symbol (
  id INTEGER PRIMARY KEY,
  symbol TEXT NOT NULL,
  local INTEGER NOT NULL CHECK (local IN (0,1)),
  file_id INTEGER REFERENCES file(id),
  kind TEXT NOT NULL, display_name TEXT NOT NULL,
  CHECK (local = 0 OR file_id IS NOT NULL)
);
CREATE UNIQUE INDEX symbol_global ON symbol(symbol) WHERE local = 0;
CREATE UNIQUE INDEX symbol_local  ON symbol(file_id, symbol) WHERE local = 1;
CREATE INDEX symbol_file ON symbol(file_id);

CREATE TABLE occurrence (
  file_id INTEGER NOT NULL REFERENCES file(id),
  start INTEGER NOT NULL, end INTEGER NOT NULL,
  symbol_id INTEGER NOT NULL REFERENCES symbol(id),
  role TEXT NOT NULL CHECK (role IN ('definition','reference','import','read')),
  PRIMARY KEY (file_id, start, end, symbol_id, role)
) WITHOUT ROWID;
CREATE INDEX occurrence_symbol ON occurrence(symbol_id, file_id);

-- A definition site of a global symbol. A symbol has one site for each declaration of it.
-- `kind` is the kind of the declaration at the site. `start`/`end` is the extent that a summary
-- covers. `anchor_*` is the declared identifier. `container_id` is the innermost site that holds
-- the extent. It is NULL for a module.
CREATE TABLE site (
  id INTEGER PRIMARY KEY,
  file_id INTEGER NOT NULL REFERENCES file(id),
  symbol_id INTEGER NOT NULL REFERENCES symbol(id),
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  anchor_start INTEGER NOT NULL, anchor_end INTEGER NOT NULL,
  start INTEGER NOT NULL, end INTEGER NOT NULL,
  body_start INTEGER, body_end INTEGER,
  container_id INTEGER REFERENCES site(id),
  CHECK ((body_start IS NULL) = (body_end IS NULL))
);
CREATE INDEX site_file ON site(file_id, start);

CREATE TABLE reference (
  id INTEGER PRIMARY KEY,
  file_id INTEGER NOT NULL REFERENCES file(id),
  start INTEGER NOT NULL, end INTEGER NOT NULL,
  kind TEXT CHECK (kind IN ('plain','member','keyword')),
  outcome TEXT NOT NULL CHECK (outcome IN ('resolved','ambiguous','unresolved','bounded')),
  target_id INTEGER REFERENCES symbol(id),
  reason TEXT,
  limited TEXT CHECK (limited IN ('work','queue-length','arena-cells','failed')),
  ambiguity TEXT CHECK (ambiguity IN ('competing','union')),
  unordered INTEGER NOT NULL DEFAULT 0 CHECK (unordered IN (0,1)),
  UNIQUE (file_id, start, end),
  CHECK ((outcome = 'resolved') = (target_id IS NOT NULL)),
  CHECK ((outcome IN ('unresolved','bounded')) = (reason IS NOT NULL)),
  CHECK (limited IS NULL OR outcome = 'resolved'),
  CHECK ((outcome = 'ambiguous') = (ambiguity IS NOT NULL)),
  CHECK (unordered = 0 OR ambiguity = 'competing')
);
CREATE INDEX reference_target ON reference(target_id) WHERE target_id IS NOT NULL;
CREATE INDEX reference_open ON reference(outcome, reason) WHERE outcome <> 'resolved';

CREATE TABLE reference_candidate (
  reference_id INTEGER NOT NULL REFERENCES reference(id),
  ordinal INTEGER NOT NULL,
  symbol_id INTEGER NOT NULL REFERENCES symbol(id),
  PRIMARY KEY (reference_id, ordinal)
) WITHOUT ROWID;

CREATE TABLE edge (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL CHECK (kind IN ('import','inheritance','override','alias','link','embed')),
  file_id INTEGER NOT NULL REFERENCES file(id),
  source_id INTEGER REFERENCES symbol(id),
  target_id INTEGER REFERENCES symbol(id),
  start INTEGER, end INTEGER,
  reference_id INTEGER REFERENCES reference(id),
  anchor_reference_id INTEGER REFERENCES reference(id),
  link_kind TEXT,
  label TEXT,
  state TEXT CHECK (state IN ('resolved','missing','ambiguous','skipped-target','none')),
  anchor_state TEXT
);
CREATE INDEX edge_file ON edge(file_id, kind);
CREATE INDEX edge_target ON edge(target_id, kind);
CREATE INDEX edge_source ON edge(source_id, kind);
CREATE INDEX edge_reference ON edge(reference_id);
CREATE INDEX edge_anchor ON edge(anchor_reference_id);

CREATE TABLE diagnostic (
  id INTEGER PRIMARY KEY,
  severity TEXT NOT NULL CHECK (severity IN ('error','warning','info')),
  stage TEXT NOT NULL, code TEXT NOT NULL, message TEXT NOT NULL,
  path TEXT,
  start INTEGER, end INTEGER,
  CHECK ((start IS NULL) = (end IS NULL))
);
CREATE INDEX diagnostic_path ON diagnostic(path);
CREATE INDEX diagnostic_code ON diagnostic(code);

-- Input that the run lost. `input_complete` is true exactly when this table is empty. A `path`
-- loss lies at a file or a folder prefix. A `run` loss lies nowhere in particular and overlaps
-- every selection.
CREATE TABLE lost_input (
  id INTEGER PRIMARY KEY,
  scope TEXT NOT NULL CHECK (scope IN ('path', 'run')),
  path TEXT,
  reason TEXT NOT NULL,
  CHECK ((scope = 'path') = (path IS NOT NULL))
);

CREATE VIEW support AS
SELECT r.id AS reference_id, r.file_id, r.start, r.end, r.target_id, r.limited,
  CASE WHEN EXISTS (SELECT 1 FROM edge e WHERE e.kind = 'link'  AND (e.reference_id = r.id OR e.anchor_reference_id = r.id)) THEN 'link'
       WHEN EXISTS (SELECT 1 FROM edge e WHERE e.kind = 'embed' AND (e.reference_id = r.id OR e.anchor_reference_id = r.id)) THEN 'embed'
       WHEN EXISTS (SELECT 1 FROM occurrence o WHERE o.file_id = r.file_id AND o.start = r.start
                    AND o.end = r.end AND o.symbol_id = r.target_id AND o.role = 'import') THEN 'import'
       ELSE 'use' END AS kind
FROM reference r JOIN symbol t ON t.id = r.target_id
WHERE r.outcome = 'resolved' AND t.local = 0
  AND NOT EXISTS (SELECT 1 FROM occurrence o WHERE o.file_id = r.file_id AND o.start = r.start
                  AND o.end = r.end AND o.symbol_id = r.target_id AND o.role = 'definition');

CREATE TABLE file_reference (
  file_id INTEGER NOT NULL REFERENCES file(id),
  target_id INTEGER NOT NULL REFERENCES symbol(id),
  kind TEXT NOT NULL CHECK (kind IN ('import','use','link','embed')),
  supports INTEGER NOT NULL,
  limited INTEGER NOT NULL,
  PRIMARY KEY (file_id, target_id, kind)
) WITHOUT ROWID;
CREATE INDEX file_reference_target ON file_reference(target_id, kind);
";

pub(crate) fn storage(error: rusqlite::Error) -> ScippyError {
    ScippyError::Storage(error.to_string())
}

/// The time that an open waits for the lock of another connection.
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// Switch a database to WAL mode. SQLite does not wait for the busy timeout when the switch
/// needs a lock that another connection holds, so this function tries again until then.
pub(crate) fn enable_wal(db: &Connection) -> Result<(), ScippyError> {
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

/// The identity and the version of a database file.
pub(crate) struct Header {
    pub(crate) application_id: i32,
    pub(crate) version: i32,
    pub(crate) has_tables: bool,
}

/// Read the header in one statement. Separate reads can mix two states of the file when
/// another connection creates the tables between them.
pub(crate) fn header(db: &Connection) -> Result<Header, ScippyError> {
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

/// Refuse a file that is not empty and not a Scippy database. The check reads only: it must
/// run before any write, so that a foreign file stays as it was.
fn refuse_foreign(found: &Header) -> Result<(), ScippyError> {
    if found.application_id == 0 && found.version == 0 {
        if found.has_tables {
            return Err(ScippyError::Storage(
                "the file is not a Scippy metalayer database: it has tables and no application id"
                    .into(),
            ));
        }
    } else if found.application_id != APPLICATION_ID {
        return Err(ScippyError::Storage(
            "the file is not a Scippy metalayer database".into(),
        ));
    }
    Ok(())
}

/// The refusals that a run needs before it may drop an older database.
///
/// The drop is the one step that a later refusal cannot undo. So `open` runs the root-set check
/// and then `refuse_first` before it drops anything.
pub(crate) struct RebuildGuard<'a> {
    /// The root set key of the run.
    pub(crate) root_key: &'a str,
    /// The project root of the run. A refusal names it.
    pub(crate) project_root: &'a str,
    /// The run may replace the root set of the database.
    pub(crate) replace_root_set: bool,
    /// Every other refusal of the run, such as the checks of the identity store. `open` calls it
    /// after the root-set check and before the drop.
    pub(crate) refuse_first: &'a dyn Fn() -> Result<(), ScippyError>,
}

/// Refuse an older database that holds another root set. A root set that the old format cannot
/// give is not readable: it gives no refusal, and the run publishes a new one.
fn guard_stored_root_set(
    tx: &Transaction<'_>,
    guard: &RebuildGuard<'_>,
) -> Result<(), ScippyError> {
    let stored: Option<(String, String)> = tx
        .query_row(
            "SELECT key, project_root FROM root_set WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap_or(None);
    match stored {
        Some((key, stored)) if key != guard.root_key && !guard.replace_root_set => {
            Err(ScippyError::RootSetMismatch {
                stored,
                requested: guard.project_root.to_owned(),
            })
        }
        _ => Ok(()),
    }
}

/// Open the database for writing. Create the tables, or rebuild a database with an older version.
///
/// With a `guard`, a rebuild first checks the stored root set, and then runs the other refusals
/// of the guard. A refusal leaves the database as it was.
pub(crate) fn open(
    path: &Path,
    guard: Option<&RebuildGuard<'_>>,
) -> Result<Connection, ScippyError> {
    let mut db = Connection::open(path).map_err(storage)?;
    db.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
    // Check the application id first. The WAL pragma writes the header of the file.
    refuse_foreign(&header(&db)?)?;
    enable_wal(&db)?;
    // A rebuild drops tables in one step. The foreign keys must wait until it ends.
    db.execute_batch("PRAGMA foreign_keys=OFF;")
        .map_err(storage)?;
    // An immediate transaction makes concurrent first opens take turns.
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let found = header(&tx)?;
    let mut rebuilt = None;
    // The file can change between the first check and the lock. Check again.
    refuse_foreign(&found)?;
    if found.application_id == 0 && found.version == 0 {
        // A new file.
    } else if found.version > SCHEMA_VERSION {
        return Err(ScippyError::Storage(newer_message(found.version)));
    } else if found.version < SCHEMA_VERSION {
        if let Some(guard) = guard {
            guard_stored_root_set(&tx, guard)?;
            (guard.refuse_first)()?;
        }
        drop_all(&tx)?;
        rebuilt = Some(found.version);
    }
    if found.version != SCHEMA_VERSION || rebuilt.is_some() {
        tx.execute_batch(DDL).map_err(storage)?;
        tx.execute_batch(&format!(
            "PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version={SCHEMA_VERSION};"
        ))
        .map_err(storage)?;
    }
    tx.commit().map_err(storage)?;
    db.execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(storage)?;
    if let Some(old) = rebuilt {
        eprintln!(
            "scippy: rebuilt the metalayer database: format version {old} became {SCHEMA_VERSION}"
        );
    }
    Ok(db)
}

/// The message for a database that a newer scippy wrote. A rebuild cannot help: it would lose
/// the facts of the newer format, and this build refuses to drop them.
pub(crate) fn newer_message(version: i32) -> String {
    format!(
        "the metalayer database has format version {version}, but this build reads version {SCHEMA_VERSION}; use a newer scippy, or delete the database"
    )
}

/// Open the database for reading. Never write, create, or rebuild it.
pub(crate) fn open_read_only(path: &Path) -> Result<Connection, ScippyError> {
    let db =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(storage)?;
    db.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
    let found = header(&db)?;
    if found.application_id != APPLICATION_ID {
        return Err(ScippyError::Storage(
            "the file is not a Scippy metalayer database; run `scippy index` to create one".into(),
        ));
    }
    if found.version > SCHEMA_VERSION {
        return Err(ScippyError::Storage(newer_message(found.version)));
    }
    if found.version != SCHEMA_VERSION {
        return Err(ScippyError::Storage(format!(
            "the metalayer database has format version {}, but this build reads version {SCHEMA_VERSION}; run `scippy index` to rebuild it",
            found.version
        )));
    }
    Ok(db)
}

/// Drop every view and table, and the indexes with them.
fn drop_all(db: &Connection) -> Result<(), ScippyError> {
    let names = |kind: &str| -> Result<Vec<String>, ScippyError> {
        let mut statement = db
            .prepare(&format!(
                "SELECT name FROM sqlite_master WHERE type='{kind}' AND name NOT LIKE 'sqlite_%'"
            ))
            .map_err(storage)?;
        let rows = statement.query_map([], |r| r.get(0)).map_err(storage)?;
        rows.collect::<Result<Vec<String>, _>>().map_err(storage)
    };
    for view in names("view")? {
        db.execute_batch(&format!("DROP VIEW \"{view}\""))
            .map_err(storage)?;
    }
    for table in names("table")? {
        db.execute_batch(&format!("DROP TABLE \"{table}\""))
            .map_err(storage)?;
    }
    Ok(())
}
