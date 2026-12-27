//! How a file is recognized, opened, rebuilt, and refused.

use std::path::Path;
use std::sync::{Arc, Barrier};

use rusqlite::Connection;
use scippy_store::{FACTS_VERSION, FactsStore, PublishOptions, StoreError};

use crate::support::*;

/// The application id of a facts database. The bytes spell "SCPY".
const APPLICATION_ID: i32 = 0x5343_5059;

fn sql(path: &Path, statements: &str) {
    Connection::open(path)
        .unwrap()
        .execute_batch(statements)
        .unwrap();
}

fn pragma(path: &Path, name: &str) -> i32 {
    Connection::open(path)
        .unwrap()
        .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
        .unwrap()
}

/// The bytes of a file and the names of the files beside it.
fn on_disk(path: &Path) -> (Vec<u8>, Vec<String>) {
    let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    (std::fs::read(path).unwrap(), names)
}

fn refusal(opened: Result<FactsStore, StoreError>) -> String {
    match opened {
        Err(StoreError::Format(message)) => message,
        Err(other) => panic!("expected a format error, got {other}"),
        Ok(_) => panic!("the open must fail"),
    }
}

/// Both opens refuse the file as foreign, and no byte of it changes.
fn assert_foreign(path: &Path) {
    let before = on_disk(path);
    for opened in [FactsStore::open(path), FactsStore::open_read_only(path)] {
        let message = refusal(opened);
        assert!(message.contains("not a Scippy"), "{message}");
    }
    assert_eq!(on_disk(path), before);
}

fn published(dir: &Path) -> std::path::PathBuf {
    publish(&mut store(dir), &one("a"));
    dir.join("facts.sqlite")
}

#[test]
fn a_new_file_gets_the_application_id_and_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("facts.sqlite");
    drop(FactsStore::open(&path).unwrap());
    assert_eq!(pragma(&path, "application_id"), APPLICATION_ID);
    assert_eq!(pragma(&path, "user_version"), FACTS_VERSION);
}

#[test]
fn an_empty_file_counts_as_new_for_a_write_open_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("facts.sqlite");
    std::fs::write(&path, "").unwrap();
    refusal(FactsStore::open_read_only(&path));
    assert_eq!(std::fs::read(&path).unwrap(), b"");
    assert_eq!(publish(&mut FactsStore::open(&path).unwrap(), &one("a")), 1);
}

#[test]
fn concurrent_first_opens_all_succeed() {
    for openers in [2, 2, 2, 2, 6, 6] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("facts.sqlite");
        let start = Arc::new(Barrier::new(openers));
        let opens: Vec<_> = (0..openers)
            .map(|_| {
                let (path, start) = (path.clone(), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    FactsStore::open(&path).map(drop)
                })
            })
            .collect();
        for open in opens {
            open.join().unwrap().unwrap();
        }
    }
}

#[test]
fn a_foreign_database_is_refused_and_left_alone() {
    for statements in [
        "CREATE TABLE t (x); INSERT INTO t VALUES (1);",
        "PRAGMA application_id=1234; PRAGMA user_version=1; CREATE TABLE t (x);",
        "PRAGMA application_id=1234;",
        "PRAGMA user_version=1;",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("foreign.sqlite");
        sql(&path, statements);
        // Byte 18 of the header is 1 in rollback mode and 2 in WAL mode.
        assert_eq!(on_disk(&path).0[18], 1);
        assert_foreign(&path);
    }
}

#[test]
fn a_foreign_database_with_a_view_only_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("views.sqlite");
    sql(&path, "CREATE VIEW v AS SELECT 1 AS x;");
    assert_foreign(&path);
}

/// A writer that stops without a close leaves its last writes in the WAL. They stay there.
#[test]
fn a_foreign_database_with_an_open_wal_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("live.sqlite");
    let writer = Connection::open(&live).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t (x); INSERT INTO t VALUES (1);")
        .unwrap();
    let wal = |path: &Path| path.with_extension("sqlite-wal");
    let path = dir.path().join("foreign.sqlite");
    std::fs::copy(&live, &path).unwrap();
    std::fs::copy(wal(&live), wal(&path)).unwrap();
    let bytes = || {
        (
            std::fs::read(&path).unwrap(),
            std::fs::read(wal(&path)).unwrap(),
        )
    };
    let before = bytes();
    for opened in [FactsStore::open(&path), FactsStore::open_read_only(&path)] {
        let message = refusal(opened);
        assert!(message.contains("not a Scippy"), "{message}");
    }
    assert_eq!(bytes(), before);
}

#[test]
fn a_file_that_is_no_database_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "text, not SQLite\n".repeat(20)).unwrap();
    assert_foreign(&path);
    for opened in [
        FactsStore::open(dir.path()),
        FactsStore::open_read_only(dir.path()),
    ] {
        assert!(refusal(opened).contains("not a Scippy"));
    }
}

#[test]
fn a_write_open_rebuilds_another_version() {
    for version in [2, FACTS_VERSION - 1, FACTS_VERSION + 1] {
        let dir = tempfile::tempdir().unwrap();
        let path = published(dir.path());
        sql(
            &path,
            &format!("CREATE TABLE left_over (x); PRAGMA user_version={version};"),
        );
        let mut rebuilt = FactsStore::open(&path).unwrap();
        assert!(rebuilt.read().unwrap().is_none(), "{version}");
        assert_eq!(pragma(&path, "user_version"), FACTS_VERSION);
        let left: i64 = Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'left_over'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "{version}");
        assert_eq!(publish(&mut rebuilt, &one("b")), 1, "{version}");
    }
}

#[test]
fn a_read_only_open_refuses_another_version_and_leaves_the_file() {
    for version in [FACTS_VERSION - 1, FACTS_VERSION + 1] {
        let dir = tempfile::tempdir().unwrap();
        let path = published(dir.path());
        sql(&path, &format!("PRAGMA user_version={version};"));
        let before = std::fs::read(&path).unwrap();
        let message = refusal(FactsStore::open_read_only(&path));
        assert!(
            message.contains(&format!("version {version}"))
                && message.contains("run `scippy index`"),
            "{message}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
fn a_read_only_open_never_creates_a_file() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["facts.sqlite", "no/such/facts.sqlite"] {
        assert!(FactsStore::open_read_only(dir.path().join(name)).is_err());
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_read_only_store_reads_and_cannot_publish() {
    let dir = tempfile::tempdir().unwrap();
    let path = published(dir.path());
    let mut reader = FactsStore::open_read_only(&path).unwrap();
    assert_eq!(read(&mut reader).snapshot, one("a"));
    let written = reader.publish(&one("b"), &PublishOptions::default());
    assert!(matches!(written, Err(StoreError::Storage(_))));
    assert_eq!(read(&mut reader).snapshot, one("a"));
}
