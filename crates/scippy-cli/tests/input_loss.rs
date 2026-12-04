//! A failed root is lost input (defect R03, difference D3), and the facts database holds the
//! losses (difference D9).
//!
//! Main at 6c1ad31b reported a root that does not exist as `warning[root-unavailable]` only. The
//! run said `input_complete: true`, and a strict run published a revision that had lost every
//! fact of the root. Now each root that a pack cannot list is a loss at the root name.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use scippy_core::{
    AnalysisResult, IndexRequest, InputLoss, LossScope, PreparedWorkspace, RootMode, analyze,
};
use scippy_loci::LociPack;
use scippy_metalayer::Metalayer;
use scippy_python::PythonPack;
use serde_json::Value;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A vault with the note `notes/n.md` and the roots `roots`, a list of `[[root]]` tables.
struct Vault {
    _dir: tempfile::TempDir,
    root: PathBuf,
    base: PathBuf,
}

fn vault(roots: &str) -> Vault {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("vault");
    write(
        &root,
        ".loci/vault.toml",
        &format!("schema = 1\nid = \"x\"\n{roots}"),
    );
    write(&root, "notes/n.md", "# N\n");
    Vault {
        _dir: dir,
        root,
        base,
    }
}

fn root_table(name: &str, path: &Path, lister: &str) -> String {
    format!(
        "[[root]]\nname = \"{name}\"\npath = \"{}\"\nlister = \"{lister}\"\n",
        path.display()
    )
}

fn snapshot(v: &Vault, mode: RootMode) -> AnalysisResult {
    let mut request = IndexRequest::new(&v.root, v.base.join("index.scip"));
    request.root_mode = mode;
    PreparedWorkspace::new(&request, &[&PythonPack, &LociPack])
        .and_then(|workspace| analyze(&workspace, None))
        .unwrap()
}

/// The losses as (path, reason).
fn losses(s: &AnalysisResult) -> Vec<(Option<&str>, &str)> {
    s.lost_input()
        .iter()
        .map(|l| (l.path(), l.reason.as_str()))
        .collect()
}

#[test]
fn a_missing_root_is_a_loss_at_the_root_name() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().canonicalize().unwrap().join("no-such-folder");
    let v = vault(&root_table("gone", &gone, "walk"));
    let s = snapshot(&v, RootMode::All);
    assert!(!s.input_complete());
    assert_eq!(losses(&s), [(Some("gone"), "root-unavailable")]);
    // The warning stays, with its code.
    assert!(s.diagnostics().iter().any(|d| d.code == "root-unavailable"));
}

#[test]
fn a_root_that_cannot_be_listed_is_a_loss_at_the_root_name() {
    // A `git` root that is no repository: `git ls-files` fails. This needs no file permission.
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().canonicalize().unwrap().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let v = vault(&root_table("plain", &plain, "git"));
    let s = snapshot(&v, RootMode::All);
    assert!(!s.input_complete());
    assert_eq!(losses(&s), [(Some("plain"), "root-list-failed")]);
    assert!(s.diagnostics().iter().any(|d| d.code == "root-list-failed"));
}

#[test]
fn a_valid_empty_root_is_not_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().canonicalize().unwrap().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let v = vault(&root_table("empty", &empty, "walk"));
    let s = snapshot(&v, RootMode::All);
    assert!(s.input_complete());
    assert!(s.lost_input().is_empty(), "{:?}", s.lost_input());
}

#[test]
fn project_only_reports_no_loss_for_extra_roots() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().canonicalize().unwrap().join("no-such-folder");
    let v = vault(&root_table("gone", &gone, "walk"));
    let s = snapshot(&v, RootMode::ProjectOnly);
    assert!(s.input_complete());
    assert!(s.lost_input().is_empty(), "{:?}", s.lost_input());
}

#[test]
fn links_only_keeps_the_link_targets_and_their_losses() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let code = base.join("code");
    write(&code, "lib.py", "def f():\n    return 1\n");
    let gone = base.join("no-such-folder");
    let both = format!(
        "{}{}",
        root_table("code", &code, "walk"),
        root_table("gone", &gone, "walk")
    );
    let v = vault(&both);
    write(&v.root, "notes/n.md", "# N\n\n[[code/lib.py]]\n");
    // The listing still names the root, so a lost root is lost, and the good root is a link target.
    let s = snapshot(&v, RootMode::LinksOnly);
    assert_eq!(losses(&s), [(Some("gone"), "root-unavailable")]);
    // A root file is a stub document, a link target. No pack parses it.
    let stub = s.documents().iter().find(|d| d.path == "code/lib.py");
    assert!(
        stub.is_some_and(|d| d.language.is_empty()),
        "{:?}",
        s.documents().iter().map(|d| &d.path).collect::<Vec<_>>()
    );
    let target = s
        .edges()
        .iter()
        .find(|e| e.path == "notes/n.md" && e.kind == "link")
        .expect("the link edge");
    assert_eq!(target.state.as_deref(), Some("resolved"), "{target:?}");
}

#[test]
fn a_loss_is_a_record_of_its_scope() {
    let loss = InputLoss::at_text("gone", "root-unavailable");
    assert!(matches!(loss.scope, LossScope::Path(_)));
}

fn index(v: &Vault, extra: &[&str], output: &Path, database: &Path) -> Output {
    common::scippy()
        .arg("index")
        .arg(&v.root)
        .args(extra)
        .arg("-o")
        .arg(output)
        .arg("--metalayer")
        .arg(database)
        .arg("--json")
        .output()
        .unwrap()
}

fn revision(database: &Path) -> (i64, bool) {
    let mut layer = Metalayer::open_read_only(database).unwrap();
    let view = layer.view().unwrap().unwrap();
    (view.revision().id, view.revision().input_complete)
}

#[test]
fn a_strict_run_after_a_publication_keeps_the_previous_revision_and_scip_file() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let code = base.join("code");
    write(&code, "lib.py", "def f():\n    return 1\n");
    let v = vault(&root_table("code", &code, "walk"));
    let output = v.base.join("index.scip");
    let database = v.base.join("layer.sqlite");
    let first = index(&v, &["--strict"], &output, &database);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let scip = fs::read(&output).unwrap();
    assert_eq!(revision(&database), (1, true));

    // The root disappears. The strict run refuses and keeps both outputs.
    fs::remove_dir_all(&code).unwrap();
    let second = index(&v, &["--strict"], &output, &database);
    assert_eq!(second.status.code(), Some(1), "{second:?}");
    assert_eq!(fs::read(&output).unwrap(), scip);
    assert_eq!(revision(&database), (1, true));

    // A run that is not strict finishes with exit 3 and records the loss.
    let third = index(&v, &[], &output, &database);
    assert_eq!(third.status.code(), Some(3), "{third:?}");
    let value: Value = serde_json::from_slice(&third.stdout).unwrap();
    assert_eq!(value["input_complete"], false, "{value}");
    assert_eq!(revision(&database), (2, false));
    let mut layer = Metalayer::open_read_only(&database).unwrap();
    let stored = layer.view().unwrap().unwrap().lost_input().unwrap();
    assert_eq!(stored, [InputLoss::at_text("code", "root-unavailable")]);
}

#[test]
fn scoped_strictness_refuses_a_root_loss_inside_its_selection_only() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().canonicalize().unwrap().join("no-such-folder");
    let v = vault(&root_table("gone", &gone, "walk"));
    let run = |scope: &str, name: &str| {
        let output = v.base.join(format!("{name}.scip"));
        let database = v.base.join(format!("{name}.sqlite"));
        index(&v, &["--strict-scope", scope], &output, &database)
    };
    // The selection is the root: refused.
    assert_eq!(run("gone", "a").status.code(), Some(1));
    // The selection lies inside the lost root: refused.
    assert_eq!(run("gone/src/deep", "b").status.code(), Some(1));
    // The selection lies outside the lost root: accepted. The run still reports the loss.
    let outside = run("notes", "c");
    assert_eq!(outside.status.code(), Some(3), "{outside:?}");
    let value: Value = serde_json::from_slice(&outside.stdout).unwrap();
    assert_eq!(value["value"]["strict_scope"]["complete"], true, "{value}");
    assert_eq!(value["input_complete"], false);
    // A prefix matches whole segments: `gon` is not `gone`.
    assert_eq!(run("gon", "d").status.code(), Some(3));
}

/// The fixture `r03_missing_root` has a root that does not exist. Main at 6c1ad31b: exit 0,
/// `input_complete: true`, and a database without the table `lost_input`. Now: exit 3,
/// `input_complete: false`, and one row in `lost_input` at the root name.
#[test]
fn the_fixture_shows_the_old_complete_run_as_a_run_with_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("fixture");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../languages/loci/tests/fixtures/r03_missing_root");
    common::copy_tree(&fixture, &root);
    let output = dir.path().join("index.scip");
    let database = dir.path().join("layer.sqlite");
    let run = common::scippy()
        .arg("index")
        .arg(&root)
        .arg("-o")
        .arg(&output)
        .arg("--metalayer")
        .arg(&database)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(3), "{run:?}");
    let value: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(value["input_complete"], false);
    let db = rusqlite::Connection::open(&database).unwrap();
    let rows: Vec<(String, Option<String>, String)> = db
        .prepare("SELECT scope, path, reason FROM lost_input")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        [(
            "path".to_string(),
            Some("gone".to_string()),
            "root-unavailable".to_string()
        )]
    );
}
