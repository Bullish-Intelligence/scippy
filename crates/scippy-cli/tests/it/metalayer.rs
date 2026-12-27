//! Publish full Scippy runs into a metalayer database, one after another.

use crate::common;

use std::fs;
use std::path::Path;

use scippy::model::{Outcome, Target};
use scippy::store::{Facts, FactsStore, PublishOptions, RelationQuery};
use scippy_core::{AnalysisResult, IndexRequest, PreparedWorkspace, analyze};
use scippy_notes::NotesPack;
use scippy_python::PythonScippyPack;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn run(root: &Path) -> AnalysisResult {
    let request = IndexRequest::new(root, "");
    PreparedWorkspace::new(&request, &[&PythonScippyPack, &NotesPack])
        .and_then(|workspace| analyze(&workspace))
        .unwrap()
}

#[test]
fn cli_publishes_each_run_and_a_parse_failure_gives_a_failed_file() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    write(&root, "module.py", "def f():\n    return 1\n\nf()\n");
    let database = scratch.path().join("layer.sqlite");
    let output = scratch.path().join("index.scip");
    let run = || {
        common::scippy()
            .args([
                "index",
                root.to_str().unwrap(),
                "--output",
                output.to_str().unwrap(),
                "--metalayer",
                database.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let first = run();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stdout).contains("metalayer revision: 1"));
    let second = run();
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    // Nothing changed, so the run keeps revision 1.
    assert!(
        String::from_utf8_lossy(&second.stdout)
            .contains("metalayer revision: 1 (kept: nothing changed, publish skipped)")
    );
    write(&root, "module.py", "def broken(:\n");
    // A syntax error loses one file. The run publishes it with the status `failed`.
    let failed = run();
    assert_eq!(
        failed.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(String::from_utf8_lossy(&failed.stderr).contains("syntax-error"));
    assert!(String::from_utf8_lossy(&failed.stdout).contains("metalayer revision: 2\n"));
    let facts = facts_of(&database);
    assert_eq!(facts.revision.id, 2);
    assert!(!facts.snapshot.input_complete());
    assert_eq!(facts.snapshot.files[0].path.as_str(), "module.py");
}

fn facts_of(database: &Path) -> Facts {
    let mut store = FactsStore::open_read_only(database).unwrap();
    store.read().unwrap().unwrap()
}

fn revision_of(database: &Path) -> i64 {
    facts_of(database).revision.id
}

/// The count of supports that `path` has for a target that contains `part`.
fn supports(store: &mut FactsStore, path: &str, part: &str) -> Option<usize> {
    let facts = store.read().unwrap().unwrap();
    let query = RelationQuery {
        path: Some(path),
        ..Default::default()
    };
    facts
        .relations(&query)
        .into_iter()
        .find(|r| r.target.symbol.contains(part))
        .map(|r| r.supports)
}

fn publish(store: &mut FactsStore, result: &AnalysisResult) -> i64 {
    store
        .publish(result.snapshot(), &PublishOptions::default())
        .unwrap()
        .revision
}

/// The outcome of the reference at `token` inside the first `text` of a file: the symbol, or
/// `ambiguous` or `unresolved`.
fn outcome<'a>(
    root: &Path,
    result: &'a AnalysisResult,
    file: &str,
    text: &str,
    token: &str,
) -> &'a str {
    let snapshot = result.snapshot();
    let source = fs::read_to_string(root.join(file)).unwrap();
    let start = (source.find(text).unwrap() + text.rfind(token).unwrap()) as u32;
    let file = snapshot.files.iter().find(|f| f.path == *file).unwrap();
    let mut references = file.references.iter();
    match &references.find(|r| r.span.start == start).unwrap().outcome {
        Outcome::Resolved { target } => match target {
            Target::Entity(id) => &snapshot.entities[id.0 as usize].symbol,
            Target::Outside(id) => &snapshot.outside[id.0 as usize].key,
        },
        Outcome::Ambiguous { .. } => "ambiguous",
        Outcome::Unresolved { .. } => "unresolved",
    }
}

#[test]
fn published_relations_follow_the_edits() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    let database = scratch.path().join("metalayer.sqlite");
    let mut store = FactsStore::open(&database).unwrap();
    write(
        &root,
        "lib.py",
        "class A:\n    value = 1\n\nclass B:\n    value = 2\n\ndef make() -> A:\n    return A()\n",
    );
    write(
        &root,
        "use.py",
        "from lib import make, missing\nitem = make()\nprint(item.value)\nprint(item.value)\nmissing()\n",
    );
    write(&root, "a.py", "def f():\n    return 1\n");
    write(&root, "b.py", "def f():\n    return 2\n");
    write(
        &root,
        "ambiguous.py",
        "import sys\nif sys.argv:\n    from a import f\nelse:\n    from b import f\nvalue = f()\n",
    );
    write(&root, "note.md", "# Note\n\n[[target#Section]]\n");
    write(&root, "target.md", "# Section\n");

    let initial = run(&root);
    let of = |file, text, token| outcome(&root, &initial, file, text, token);
    assert_eq!(of("use.py", "missing()", "missing"), "unresolved");
    assert_eq!(of("ambiguous.py", "value = f()", "f"), "ambiguous");
    assert!(of("use.py", "print(item.value)", "value").contains("A#value"));
    assert_eq!(publish(&mut store, &initial), 1);
    assert_eq!(supports(&mut store, "use.py", "A#value"), Some(2));

    // A second run gives the same facts, and the publication keeps the revision.
    let unchanged = run(&root);
    assert_eq!(unchanged.snapshot(), initial.snapshot());
    assert_eq!(publish(&mut store, &unchanged), 1);
    {
        let facts = store.read().unwrap().unwrap();
        assert_eq!(facts.revision.id, 1);
        // The facts of the published revision equal the facts of the second run.
        assert_eq!(&facts.snapshot, unchanged.snapshot());
    }

    write(
        &root,
        "lib.py",
        "class A:\n    value = 1\n\nclass B:\n    value = 2\n\ndef make() -> B:\n    return B()\n\ndef missing():\n    pass\n",
    );
    let next = run(&root);
    let of = |text, token| outcome(&root, &next, "use.py", text, token);
    assert!(of("print(item.value)", "value").contains("B#value"));
    assert!(of("missing()", "missing").contains("missing()."));
    assert_eq!(publish(&mut store, &next), 2);
    assert_eq!(supports(&mut store, "use.py", "A#value"), None);

    write(
        &root,
        "use.py",
        "from lib import make, missing\nitem = make()\nprint(item.value)\nmissing()\n",
    );
    let one = run(&root);
    publish(&mut store, &one);
    assert_eq!(supports(&mut store, "use.py", "B#value"), Some(1));

    write(
        &root,
        "use.py",
        "from lib import make, missing\nitem = make()\nmissing()\n",
    );
    write(&root, "target.md", "# Renamed\n");
    fs::remove_file(root.join("b.py")).unwrap();
    let removed = run(&root);
    publish(&mut store, &removed);
    assert_eq!(supports(&mut store, "use.py", "B#value"), None);
    drop(store);
    assert_eq!(revision_of(&database), 4);
    // The stored facts hold the last run only, with no rows of the removed file.
    assert_eq!(&facts_of(&database).snapshot, removed.snapshot());
    // The database after all these edits gives the export of a fresh database.
    let fresh = scratch.path().join("fresh.sqlite");
    publish(&mut FactsStore::open(&fresh).unwrap(), &removed);
    assert_eq!(export(&database), export(&fresh));
}

/// The value of `metalayer export`.
fn export(database: &Path) -> serde_json::Value {
    let output = common::scippy()
        .args(["metalayer", "export", "--json", "--db"])
        .arg(database)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut envelope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    envelope["value"].take()
}

#[test]
fn another_project_root_is_refused_until_the_flag_replaces_it() {
    let scratch = tempfile::tempdir().unwrap();
    let first = scratch.path().join("first");
    let second = scratch.path().join("second");
    write(&first, "a.py", "x = 1\n");
    write(&second, "b.py", "y = 2\n");
    let database = scratch.path().join("layer.sqlite");
    let output = scratch.path().join("index.scip");
    let index = |root: &Path, replace: bool| {
        let mut command = common::scippy();
        command
            .arg("index")
            .arg(root)
            .arg("-o")
            .arg(&output)
            .arg("--metalayer")
            .arg(&database);
        if replace {
            command.arg("--replace-root-set");
        }
        command.output().unwrap()
    };
    assert!(index(&first, false).status.success());
    let scip = fs::read(&output).unwrap();
    let refused = index(&second, false);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("root set"));
    assert_eq!(revision_of(&database), 1);
    assert_eq!(fs::read(&output).unwrap(), scip);
    let replaced = index(&second, true);
    assert!(
        replaced.status.success(),
        "{}",
        String::from_utf8_lossy(&replaced.stderr)
    );
    assert_eq!(revision_of(&database), 2);
}

fn scippy_index(root: &Path, flags: &[(&str, &Path)]) -> std::process::Output {
    let mut command = common::scippy();
    command.arg("index").arg(root);
    for (flag, path) in flags {
        command.arg(flag).arg(path);
    }
    command.output().unwrap()
}

#[test]
fn output_and_metalayer_on_one_path_fail_and_keep_the_database() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "module.py", "x = 1\n");
    let database = scratch.path().join("layer.sqlite");
    let first = scippy_index(
        &root,
        &[
            ("-o", &scratch.path().join("a.scip")),
            ("--metalayer", &database),
        ],
    );
    assert!(first.status.success());
    let before = fs::read(&database).unwrap();
    let clash = scippy_index(&root, &[("-o", &database), ("--metalayer", &database)]);
    assert!(!clash.status.success());
    assert!(String::from_utf8_lossy(&clash.stderr).contains("name the same file"));
    assert_eq!(fs::read(&database).unwrap(), before);
}

#[test]
fn a_path_that_reaches_the_same_file_through_dots_fails() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "module.py", "x = 1\n");
    fs::create_dir(scratch.path().join("sub")).unwrap();
    let plain = scratch.path().join("layer.sqlite");
    let dotted = scratch.path().join("sub/../layer.sqlite");
    let clash = scippy_index(&root, &[("-o", &dotted), ("--metalayer", &plain)]);
    assert!(!clash.status.success());
}

#[test]
fn a_trace_on_a_sqlite_sidecar_path_fails() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "module.py", "x = 1\n");
    let database = scratch.path().join("layer.sqlite");
    let wal = scratch.path().join("layer.sqlite-wal");
    let clash = scippy_index(
        &root,
        &[
            ("-o", &scratch.path().join("a.scip")),
            ("--metalayer", &database),
            ("--trace", &wal),
        ],
    );
    assert!(!clash.status.success());
    assert!(String::from_utf8_lossy(&clash.stderr).contains("SQLite"));
}

#[test]
fn a_failed_publish_keeps_the_old_output_file() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "module.py", "x = 1\n");
    let output = scratch.path().join("index.scip");
    fs::write(&output, b"old index").unwrap();
    // The database cannot be made: its folder is a file.
    let blocker = scratch.path().join("blocker");
    fs::write(&blocker, "a file\n").unwrap();
    let database = blocker.join("layer.sqlite");
    let failed = scippy_index(&root, &[("-o", &output), ("--metalayer", &database)]);
    assert!(!failed.status.success(), "{failed:?}");
    assert_eq!(fs::read(&output).unwrap(), b"old index");
}
