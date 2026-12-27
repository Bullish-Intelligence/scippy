//! Check the status of each file, the `--strict` flag, and the publish of a lossy run.

use crate::common;
use common::copy_tree;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

use scippy::model::FileStatus;
use scippy::store::{Facts, FactsStore, PublishOptions, RelationQuery};
use scippy_core::{AnalysisResult, IndexReport, IndexRequest, PreparedWorkspace, analyze};
use scippy_python::PythonScippyPack;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn snapshot(
    root: &Path,
    configure: impl FnOnce(&mut IndexRequest),
) -> (IndexReport, AnalysisResult) {
    let out = tempfile::tempdir().unwrap();
    let mut request = IndexRequest::new(root, out.path().join("index.scip"));
    configure(&mut request);
    PreparedWorkspace::new(&request, &[&PythonScippyPack])
        .and_then(|workspace| analyze(&workspace))
        .map(|result| (result.report().clone(), result))
        .unwrap()
}

fn facts_of(database: &Path) -> Facts {
    let mut store = FactsStore::open_read_only(database).unwrap();
    store.read().unwrap().unwrap()
}

/// Publish a run into a new database, and read it back.
fn published(database: &Path, result: &AnalysisResult) -> Facts {
    FactsStore::open(database)
        .unwrap()
        .publish(result.snapshot(), &PublishOptions::default())
        .unwrap();
    facts_of(database)
}

/// The paths of the files with this status, such as `indexed`.
fn with_status<'a>(facts: &'a Facts, status: &str) -> Vec<&'a str> {
    facts
        .snapshot
        .files
        .iter()
        .filter(|f| f.status.code() == status)
        .map(|f| f.path.as_str())
        .collect()
}

/// The rows as (path, status, reason).
fn rows(snapshot: &AnalysisResult) -> Vec<(&str, &str, &str)> {
    snapshot
        .snapshot()
        .files
        .iter()
        .filter_map(|f| match f.status {
            FileStatus::Lost(reason) => Some((f.path.as_str(), f.status.code(), reason.code())),
            FileStatus::Indexed => None,
        })
        .collect()
}

#[test]
fn every_loss_has_a_file_row_and_the_counts_agree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "good.py", "def f():\n    return 1\n");
    write(&root, "bad.py", "def broken(:\n");
    write(&root, "a.py", "def f():\n    return 1\n");
    write(&root, "a/__init__.py", "def f():\n    return 2\n");
    write(&root, "big.py", &format!("x = '{}'\n", "y".repeat(400)));
    fs::write(root.join("latin.py"), [0xff, 0xfe, b'\n']).unwrap();
    std::os::unix::fs::symlink("good.py", root.join("link.py")).unwrap();
    write(&root, "locked.py", "x = 1\n");
    let locked = root.join("locked.py");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = fs::read(&locked).is_err();
    let (report, snapshot) = snapshot(&root, |r| r.limits.max_file_bytes = 200);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();

    let mut expected = vec![
        ("a.py", "shadowed", "shadowed-file"),
        ("big.py", "skipped", "file-too-large"),
        ("latin.py", "skipped", "invalid-utf8"),
        ("link.py", "skipped", "symlink-skipped"),
    ];
    if unreadable {
        expected.push(("locked.py", "failed", "unreadable-file"));
    }
    expected.sort_unstable();
    assert_eq!(rows(&snapshot), expected);
    assert!(!snapshot.snapshot().input_complete());
    // Every skipped or failed file has a row, and a shadowed file counts apart.
    let lossy = rows(&snapshot)
        .iter()
        .filter(|(_, status, _)| *status != "shadowed")
        .count();
    assert_eq!(report.files_skipped + report.discovery_skipped, lossy);
    assert_eq!(report.files_shadowed, 1);

    // The database holds the same rows, and the input is incomplete.
    let facts = published(&dir.path().join("layer.sqlite"), &snapshot);
    assert!(!facts.snapshot.input_complete());
    assert_eq!(with_status(&facts, "shadowed"), ["a.py"]);
    assert_eq!(
        with_status(&facts, "indexed"),
        ["a/__init__.py", "bad.py", "good.py"]
    );
    assert!(with_status(&facts, "skipped").contains(&"link.py"));
}

#[test]
fn a_shadowed_file_leaves_the_input_complete() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "a.py", "def f():\n    return 1\n");
    write(&root, "a/__init__.py", "def f():\n    return 2\n");
    let (report, snapshot) = snapshot(&root, |_| {});
    assert_eq!(rows(&snapshot), [("a.py", "shadowed", "shadowed-file")]);
    assert_eq!((report.files_skipped, report.files_shadowed), (0, 1));
    assert!(
        snapshot.snapshot().input_complete(),
        "{:?}",
        snapshot.snapshot().diagnostics
    );
    let facts = published(&dir.path().join("layer.sqlite"), &snapshot);
    assert!(facts.snapshot.input_complete());
}

#[test]
fn the_files_after_the_total_limit_have_rows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    for name in ["a.py", "b.py", "c.py"] {
        write(&root, name, &format!("x = '{}'\n", "y".repeat(20)));
    }
    let (report, snapshot) = snapshot(&root, |r| r.limits.max_total_bytes = 40);
    assert_eq!(
        rows(&snapshot),
        [
            ("b.py", "skipped", "input-limit-reached"),
            ("c.py", "skipped", "input-limit-reached")
        ]
    );
    assert_eq!(report.discovery_skipped, 2);
    assert!(!snapshot.snapshot().input_complete());
}

fn scippy(args: &[&str], paths: &[(&str, &Path)]) -> Output {
    let mut command = common::scippy();
    command.arg("index").args(args);
    for (flag, path) in paths {
        command.arg(flag).arg(path);
    }
    command.output().unwrap()
}

#[test]
fn a_syntax_error_publishes_and_strict_rejects_it_and_keeps_every_file() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "good.py", "def f():\n    return 1\n\nf()\n");
    let database = scratch.path().join("layer.sqlite");
    let output = scratch.path().join("index.scip");
    let paths: [(&str, &Path); 2] = [("-o", &output), ("--metalayer", &database)];
    let index = |strict: bool| {
        let mut args = vec![root.to_str().unwrap()];
        if strict {
            args.push("--strict");
        }
        scippy(&args, &paths)
    };
    assert!(index(true).status.success());
    let kept_scip = fs::read(&output).unwrap();
    let revision = |db: &Path| {
        let facts = facts_of(db);
        (
            facts.revision.id,
            facts.snapshot.input_complete(),
            facts.revision.strict,
        )
    };
    assert_eq!(revision(&database), (1, true, true));
    let kept_db = fs::read(&database).unwrap();

    write(&root, "bad.py", "def broken(:\n");
    // A strict run rejects the lost input. The database and the SCIP file stay as they were.
    let strict = index(true);
    assert_eq!(strict.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&strict.stderr);
    assert!(
        stderr.contains("syntax-error") && stderr.contains("incomplete"),
        "{stderr}"
    );
    assert_eq!(fs::read(&output).unwrap(), kept_scip);
    assert_eq!(fs::read(&database).unwrap(), kept_db);
    assert_eq!(revision(&database), (1, true, true));

    // A run without `--strict` publishes the lost input and exits with the code 3
    // (finished, incomplete).
    let lax = index(false);
    assert_eq!(
        lax.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&lax.stderr)
    );
    assert!(String::from_utf8_lossy(&lax.stderr).contains("syntax-error"));
    assert_eq!(revision(&database), (2, false, false));
    let facts = facts_of(&database);
    let indexed = with_status(&facts, "indexed");
    assert!(
        indexed.contains(&"bad.py"),
        "the file with a syntax error keeps its facts: {indexed:?}"
    );
    assert!(with_status(&facts, "failed").is_empty());
}

#[test]
fn a_strict_run_with_lost_input_opens_no_database_and_writes_no_file() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "bad.py", "def broken(:\n");
    let database = scratch.path().join("layer.sqlite");
    let output = scratch.path().join("index.scip");
    let paths: [(&str, &Path); 2] = [("-o", &output), ("--metalayer", &database)];
    let strict = scippy(&[root.to_str().unwrap(), "--strict"], &paths);
    assert_eq!(strict.status.code(), Some(1));
    assert!(!database.exists());
    assert!(!output.exists());
}

#[test]
fn a_strict_run_without_metalayer_rejects_lost_input_and_keeps_the_output() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "good.py", "def f():\n    return 1\n\nf()\n");
    let output = scratch.path().join("index.scip");
    let paths: [(&str, &Path); 1] = [("-o", &output)];
    let root_arg = root.to_str().unwrap();
    assert!(scippy(&[root_arg, "--strict"], &paths).status.success());
    let kept = fs::read(&output).unwrap();

    // A syntax error is lost input. The strict run fails and leaves the file as it was.
    write(&root, "bad.py", "def broken(:\n");
    let strict = scippy(&[root_arg, "--strict"], &paths);
    assert_eq!(strict.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&strict.stderr);
    assert!(
        stderr.contains("syntax-error") && stderr.contains("incomplete"),
        "{stderr}"
    );
    assert_eq!(fs::read(&output).unwrap(), kept);

    // Without `--strict`, the same run exits with the code 3 (finished, incomplete) and writes
    // the file.
    fs::remove_file(&output).unwrap();
    let lax = scippy(&[root_arg], &paths);
    assert_eq!(
        lax.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&lax.stderr)
    );
    assert!(String::from_utf8_lossy(&lax.stderr).contains("syntax-error"));
    assert!(output.exists());
}

#[test]
fn a_complete_run_exits_with_0_and_a_lost_input_run_with_3() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "good.py", "def f():\n    return 1\n\nf()\n");
    let output = scratch.path().join("index.scip");
    let paths: [(&str, &Path); 1] = [("-o", &output)];
    let root_arg = root.to_str().unwrap();
    assert_eq!(scippy(&[root_arg], &paths).status.code(), Some(0));
    write(&root, "bad.py", "def broken(:\n");
    assert_eq!(scippy(&[root_arg], &paths).status.code(), Some(3));
    assert_eq!(scippy(&[root_arg, "--json"], &paths).status.code(), Some(3));
}

#[test]
#[ignore = "slow: runs in opt:slow"]
fn the_scippy_sources_publish() {
    let repository: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("scippy");
    for part in ["crates", "languages"] {
        copy_tree(&repository.join(part), &root.join(part));
    }
    let database = scratch.path().join("layer.sqlite");
    let output = scratch.path().join("index.scip");
    let paths: [(&str, &Path); 2] = [("-o", &output), ("--metalayer", &database)];
    let run = scippy(&[root.to_str().unwrap()], &paths);
    // The fixtures syntax_error/bad.py and syntax_error/bad.ts lose input, so the run ends with 3.
    assert_eq!(
        run.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let facts = facts_of(&database);
    assert!(with_status(&facts, "indexed").len() > 10);
    assert!(facts.counts().references.values().sum::<usize>() > 100);
    assert!(facts.relations(&RelationQuery::default()).len() > 10);
    assert_eq!(facts.revision.id, 1);
}
