//! One publication encodes SCIP once. A strict refusal comes before every writer. A run with
//! lost input publishes it, and a limited search is not lost input.

use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{IndexRequest, LanguagePack, encode_calls};
use scippy_metalayer::{IndexFailure, Metalayer, PublishTarget, Strictness, index_and_publish};
use scippy_python::PythonPack;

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

    fn target(&self) -> PublishTarget {
        PublishTarget {
            database: self.database.clone(),
            identity: None,
            replace_root_set: false,
        }
    }

    fn run(
        &self,
        request: &IndexRequest,
        strictness: &Strictness,
        with_database: bool,
    ) -> Result<scippy_metalayer::IndexRun, IndexFailure> {
        let packs: [&dyn LanguagePack; 1] = [&PythonPack];
        let target = self.target();
        index_and_publish(
            request,
            &packs,
            strictness,
            with_database.then_some(&target),
        )
    }

    fn revision(&self) -> (i64, bool, bool) {
        let mut layer = Metalayer::open_read_only(&self.database).unwrap();
        let view = layer.view().unwrap().unwrap();
        let info = view.revision();
        (info.id, info.input_complete, info.analysis_exact)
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
    assert!(again.publication.unwrap().skipped);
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
    let mut layer = Metalayer::open_read_only(&p.database).unwrap();
    let view = layer.view().unwrap().unwrap();
    let written = fs::read(&p.output).unwrap();
    assert_eq!(view.revision().scip_sha256.len(), 64);
    assert_eq!(view.revision().scip_size, written.len() as u64);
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
            scippy_core::ScippyError::Incomplete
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
    assert!(!run.facts.input_complete);
    assert_eq!(p.revision(), (1, false, true));
    assert!(exists(&p.output));
}

#[test]
fn a_limited_search_is_not_refused_by_a_strict_run() {
    let p = project();
    let mut request = p.request();
    request.resolve_limits.max_work = 1;
    let run = p.run(&request, &Strictness::Run, true).unwrap();
    assert!(run.facts.input_complete);
    assert!(
        !run.facts.analysis_exact,
        "the limit must bound a reference"
    );
    assert_eq!(p.revision(), (1, true, false));
}
