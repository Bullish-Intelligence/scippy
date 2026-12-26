//! One publication encodes SCIP once. A strict refusal comes before every writer. A run with
//! lost input publishes it, and a limited search is not lost input.

use std::fs;
use std::path::{Path, PathBuf};

use scippy::store::{FACTS_VERSION, Facts, FactsStore, StoreError};
use scippy::{Databases, Error, IndexFailure, IndexRun, Strictness, index_and_publish};
use scippy_core::{IndexRequest, LanguagePack, encode_calls};
use scippy_python::PythonScippyPack;

const GOOD: &str = "def f():\n    return 1\n\n\nf()\n";

struct Project {
    _scratch: tempfile::TempDir,
    root: PathBuf,
    output: PathBuf,
    database: PathBuf,
}

fn project() -> Project {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("good.py"), GOOD).unwrap();
    Project {
        output: scratch.path().join("index.scip"),
        database: scratch.path().join("layer.sqlite"),
        root,
        _scratch: scratch,
    }
}

impl Project {
    fn request(&self) -> IndexRequest {
        IndexRequest::new(&self.root, &self.output)
    }

    /// The facts database only, without an identity store.
    fn databases(&self) -> Databases {
        Databases {
            identity: None,
            ..Databases::new(&self.database)
        }
    }

    fn run(
        &self,
        request: &IndexRequest,
        strictness: &Strictness,
        with_database: bool,
    ) -> Result<IndexRun, IndexFailure> {
        let packs: [&dyn LanguagePack; 1] = [&PythonScippyPack];
        let databases = self.databases();
        index_and_publish(
            request,
            &packs,
            strictness,
            with_database.then_some(&databases),
        )
    }

    fn facts(&self) -> Facts {
        let mut store = FactsStore::open_read_only(&self.database).unwrap();
        store.read().unwrap().unwrap()
    }

    fn revision(&self) -> (i64, bool, bool) {
        let facts = self.facts();
        (
            facts.revision.id,
            facts.snapshot.input_complete(),
            facts.snapshot.analysis_exact(),
        )
    }

    fn lose_input(&self) {
        fs::write(self.root.join("bad.py"), "def broken(:\n").unwrap();
    }
}

fn exists(path: &Path) -> bool {
    path.exists()
}

#[test]
fn one_publication_encodes_once_with_a_database_and_without() {
    let p = project();
    let before = encode_calls(&p.root);
    p.run(&p.request(), &Strictness::Off, true).unwrap();
    assert_eq!(encode_calls(&p.root) - before, 1, "with a database");
    let first = fs::read(&p.output).unwrap();
    // An unchanged rerun skips the facts, and it still encodes once and writes the same file.
    let before = encode_calls(&p.root);
    let again = p.run(&p.request(), &Strictness::Off, true).unwrap();
    assert!(again.published.unwrap().skipped);
    assert_eq!(encode_calls(&p.root) - before, 1, "an unchanged rerun");
    assert_eq!(fs::read(&p.output).unwrap(), first);
    let before = encode_calls(&p.root);
    p.run(&p.request(), &Strictness::Off, false).unwrap();
    assert_eq!(encode_calls(&p.root) - before, 1, "without a database");
    assert_eq!(fs::read(&p.output).unwrap(), first);
}

#[test]
fn the_revision_records_the_size_of_the_file_that_the_run_wrote() {
    let p = project();
    p.run(&p.request(), &Strictness::Run, true).unwrap();
    let facts = p.facts();
    let written = fs::read(&p.output).unwrap();
    assert_eq!(facts.revision.scip_sha256.len(), 64);
    assert_eq!(facts.revision.scip_size, written.len() as u64);
}

#[test]
fn a_strict_refusal_encodes_nothing_and_opens_no_writer() {
    let p = project();
    p.lose_input();
    let before = encode_calls(&p.root);
    for strictness in [
        Strictness::Run,
        Strictness::from_flags(false, &["bad.py".to_string()]).unwrap(),
    ] {
        let failure = match p.run(&p.request(), &strictness, true) {
            Err(failure) => failure,
            Ok(_) => panic!("a strict run must refuse lost input"),
        };
        assert!(matches!(
            failure.error,
            Error::Store(StoreError::Incomplete)
        ));
        assert!(!failure.diagnostics.is_empty());
    }
    assert_eq!(encode_calls(&p.root), before, "a refusal encodes nothing");
    assert!(!exists(&p.database), "a refusal creates no database");
    assert!(!exists(&p.output), "a refusal writes no SCIP file");
}

#[test]
fn a_strict_refusal_keeps_the_old_revision_and_the_old_scip_file() {
    let p = project();
    p.run(&p.request(), &Strictness::Run, true).unwrap();
    let old_scip = fs::read(&p.output).unwrap();
    let old_db = fs::read(&p.database).unwrap();
    assert_eq!(p.revision(), (1, true, true));
    p.lose_input();
    let refused = p.run(&p.request(), &Strictness::Run, true);
    assert!(refused.is_err());
    assert_eq!(fs::read(&p.output).unwrap(), old_scip);
    assert_eq!(fs::read(&p.database).unwrap(), old_db);
    assert_eq!(p.revision(), (1, true, true));
}

#[test]
fn a_run_that_is_not_strict_publishes_the_lost_input() {
    let p = project();
    p.lose_input();
    let run = p.run(&p.request(), &Strictness::Off, true).unwrap();
    assert!(!run.indexed.input_complete());
    assert_eq!(p.revision(), (1, false, true));
    assert!(exists(&p.output));
}

// ---- Refusals and other format versions ----

/// Set the format version of a database file.
fn set_version(path: &Path, version: i32) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version={version};"))
        .unwrap();
}

#[test]
fn another_root_set_is_refused_and_the_facts_stay() {
    let p = project();
    p.run(&p.request(), &Strictness::Off, true).unwrap();
    let before = p.facts();
    // Another project root indexes into the same database.
    let other = project();
    let request = IndexRequest::new(&other.root, &p.output);
    let refused = match p.run(&request, &Strictness::Off, true) {
        Err(failure) => failure.error,
        Ok(_) => panic!("another root set must be refused"),
    };
    assert!(
        matches!(refused, Error::Store(StoreError::RootSetMismatch { .. })),
        "{refused}"
    );
    assert!(
        refused
            .to_string()
            .starts_with("the database holds the root set "),
        "{refused}"
    );
    assert_eq!(p.facts(), before);
    // With `replace_root_set`, the run publishes.
    let databases = Databases {
        replace_root_set: true,
        ..p.databases()
    };
    let packs: [&dyn LanguagePack; 1] = [&PythonScippyPack];
    index_and_publish(&request, &packs, &Strictness::Off, Some(&databases)).unwrap();
    let after = p.facts();
    assert_eq!(after.revision.id, 2);
    assert_ne!(
        after.snapshot.run.project_root,
        before.snapshot.run.project_root
    );
}

#[test]
fn an_identity_refusal_keeps_the_facts() {
    let p = project();
    let identity = p.output.with_file_name("layer.identity.db");
    let databases = Databases {
        identity: Some(identity.clone()),
        ..p.databases()
    };
    let packs: [&dyn LanguagePack; 1] = [&PythonScippyPack];
    index_and_publish(&p.request(), &packs, &Strictness::Off, Some(&databases)).unwrap();
    // A newer identity store is a refusal that only the identity store can make.
    set_version(&identity, 99);
    let before = p.facts();
    // The next run has other facts, so a publish would change the database.
    fs::write(p.root.join("more.py"), "x = 1\n").unwrap();
    let refused = index_and_publish(&p.request(), &packs, &Strictness::Off, Some(&databases));
    assert!(refused.is_err(), "a newer identity store must be refused");
    assert_eq!(p.facts(), before);
}

/// The facts database is made again by a run, so `index` rebuilds any other version of it.
#[test]
fn another_format_version_is_refused_by_a_reader_and_rebuilt_by_a_run() {
    for version in [FACTS_VERSION - 1, FACTS_VERSION + 1] {
        let p = project();
        p.run(&p.request(), &Strictness::Off, true).unwrap();
        set_version(&p.database, version);
        assert!(matches!(
            FactsStore::open_read_only(&p.database),
            Err(StoreError::Format(_))
        ));
        p.run(&p.request(), &Strictness::Off, true).unwrap();
        assert_eq!(p.revision(), (1, true, true), "version {version}");
    }
}

#[test]
fn a_selection_of_the_whole_project_records_strict_in_the_revision() {
    for (scope, strict) in [(".", true), ("good.py", false)] {
        let p = project();
        let strictness = Strictness::from_flags(false, &[scope.to_string()]).unwrap();
        p.run(&p.request(), &strictness, true).unwrap();
        assert_eq!(p.facts().revision.strict, strict, "{scope}");
    }
}
