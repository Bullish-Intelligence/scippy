//! The rules that both databases share: how a file is recognized, opened, and refused.

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, OpenFlags, TransactionBehavior};

use crate::error::StoreError;

/// The time that an open waits for the lock of another connection.
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn storage(error: rusqlite::Error) -> StoreError {
    StoreError::Storage(error.to_string())
}

/// What an open for writing does with a database that has another format version.
pub(crate) enum OtherVersion {
    /// Drop the content and create the tables again. For data that a run makes again.
    Rebuild,
    /// Refuse the file and leave it as it is. For data that only the user has.
    Refuse,
}

/// The format of one database.
pub(crate) struct Format {
    /// Marks the file, in the header of SQLite.
    pub application_id: i32,
    /// The one version that this code reads and writes. Change it with the tables.
    pub version: i32,
    /// The name of the database in a message.
    pub name: &'static str,
    /// What the user can do about another version.
    pub advice: &'static str,
    pub tables: &'static str,
    pub other_version: OtherVersion,
}

impl Format {
    /// The refusal of a database with another version.
    pub(crate) fn wrong_version(&self, path: &Path, found: i32) -> StoreError {
        StoreError::Format(format!(
            "the {} {} has format version {found}, but this build reads version {}; {}",
            self.name,
            path.display(),
            self.version,
            self.advice
        ))
    }

    fn foreign(&self, path: &Path) -> StoreError {
        StoreError::Format(format!("{} is not a Scippy {}", path.display(), self.name))
    }

    /// Open an existing file with no right to write, and read its header.
    fn look(&self, path: &Path) -> Result<(Connection, Header), StoreError> {
        if path.is_dir() {
            return Err(self.foreign(path));
        }
        let db =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(storage)?;
        db.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
        let header = self.header(&db, path)?;
        Ok((db, header))
    }

    /// Open the database for reading. It never writes, creates, or rebuilds the file.
    pub(crate) fn open_read_only(&self, path: &Path) -> Result<Connection, StoreError> {
        let (db, found) = self.look(path)?;
        if found.application_id != self.application_id {
            return Err(self.foreign(path));
        }
        if found.version != self.version {
            return Err(self.wrong_version(path, found.version));
        }
        Ok(db)
    }

    /// Open the database for writing. Create the file and its tables when they are missing.
    pub(crate) fn open(&self, path: &Path) -> Result<Connection, StoreError> {
        // Look at the file through a reader first. A writer can change the bytes of a file that it
        // refuses: it folds the WAL of a foreign database into the file when it closes.
        if path.exists() {
            self.accept(&self.look(path)?.1, path)?;
        }
        let mut db = Connection::open(path).map_err(storage)?;
        db.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
        enable_wal(&db)?;
        // A rebuild drops tables in one step, so the foreign keys wait until it ends. The pragma
        // has no effect inside a transaction.
        db.execute_batch("PRAGMA foreign_keys=OFF;")
            .map_err(storage)?;
        // An immediate transaction makes concurrent first opens take turns. The file can change
        // before the lock, so check again.
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let found = self.header(&tx, path)?;
        self.accept(&found, path)?;
        if found.application_id == 0 || found.version != self.version {
            drop_tables(&tx)?;
            tx.execute_batch(&format!(
                "{} PRAGMA application_id={}; PRAGMA user_version={};",
                self.tables, self.application_id, self.version
            ))
            .map_err(storage)?;
        }
        tx.commit().map_err(storage)?;
        db.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(storage)?;
        Ok(db)
    }

    /// Read the header in one statement. Separate reads can mix two states of the file when
    /// another connection creates the tables between them.
    fn header(&self, db: &Connection, path: &Path) -> Result<Header, StoreError> {
        db.query_row(
            "SELECT (SELECT application_id FROM pragma_application_id), \
             (SELECT user_version FROM pragma_user_version), \
             EXISTS(SELECT 1 FROM sqlite_master)",
            [],
            |r| {
                Ok(Header {
                    application_id: r.get(0)?,
                    version: r.get(1)?,
                    has_content: r.get(2)?,
                })
            },
        )
        .map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::NotADatabase) => self.foreign(path),
            _ => storage(error),
        })
    }

    /// Refuse a file that this code must not write.
    fn accept(&self, found: &Header, path: &Path) -> Result<(), StoreError> {
        let new = found.application_id == 0 && found.version == 0 && !found.has_content;
        if new {
            return Ok(());
        }
        if found.application_id != self.application_id {
            return Err(self.foreign(path));
        }
        match self.other_version {
            OtherVersion::Refuse if found.version != self.version => {
                Err(self.wrong_version(path, found.version))
            }
            _ => Ok(()),
        }
    }
}

/// Switch a database to WAL mode. SQLite does not wait for the busy timeout when the switch
/// needs a lock that another connection holds, so this function tries again until then.
fn enable_wal(db: &Connection) -> Result<(), StoreError> {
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

struct Header {
    application_id: i32,
    version: i32,
    has_content: bool,
}

/// Drop every view and table, and the indexes with them.
fn drop_tables(db: &Connection) -> Result<(), StoreError> {
    let found: Vec<(String, String)> = db
        .prepare(
            "SELECT type, name FROM sqlite_master
             WHERE type IN ('view','table') AND name NOT LIKE 'sqlite_%' ORDER BY type DESC",
        )
        .and_then(|mut st| {
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()
        })
        .map_err(storage)?;
    for (kind, name) in found {
        db.execute_batch(&format!("DROP {kind} \"{name}\""))
            .map_err(storage)?;
    }
    Ok(())
}
