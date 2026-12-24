//! Admission checks of the roots: a dependency alias settles a name that two roots share, a
//! nested root gets a `root-overlap` warning and keeps its files, and `--strict-scope` refuses
//! only for lost input inside a selection.

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use scippy_core::{AnalysisResult, IndexRequest, PreparedWorkspace, ReferenceOutcome, analyze};
use scippy_loci::LociPack;
use scippy_metalayer::Metalayer;
use scippy_python::PythonPack;
use serde_json::Value;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn snapshot(vault: &Path) -> AnalysisResult {
    let out = tempfile::tempdir().unwrap();
    let request = IndexRequest::new(vault, out.path().join("index.scip"));
    PreparedWorkspace::new(&request, &[&PythonPack, &LociPack])
        .and_then(|workspace| analyze(&workspace, None))
        .unwrap()
}

/// The text of the error that a run with an invalid vault gives.
fn prepare_error(vault: &Path) -> String {
    let out = tempfile::tempdir().unwrap();
    let request = IndexRequest::new(vault, out.path().join("index.scip"));
    match PreparedWorkspace::new(&request, &[&PythonPack, &LociPack])
        .and_then(|workspace| analyze(&workspace, None))
    {
        Err(error @ scippy_core::ScippyError::Prepare(_)) => error.to_string(),
        other => panic!("expected a preparation error: {:?}", other.map(|_| ())),
    }
}

fn walk_root(name: &str, path: &Path, extra: &str) -> String {
    format!(
        "[[root]]\nname = \"{name}\"\npath = \"{}\"\nlister = \"walk\"\n{extra}\n",
        path.display()
    )
}

// ---- Part A: dependency aliases ----

/// Roots `one` and `two` both name their package `lib`. The roots `app` and `app2` need `lib`.
/// `vault_extra` goes into `vault.toml`. `app_extra` goes into the root table of `app`.
struct Collision {
    _dir: tempfile::TempDir,
    vault: PathBuf,
}

fn collision(vault_extra: &str, app_extra: &str) -> Collision {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let mut roots = String::new();
    for (name, deps) in [
        ("app", true),
        ("app2", true),
        ("one", false),
        ("two", false),
    ] {
        let path = base.join(name);
        let extra = if name == "app" { app_extra } else { "" };
        roots += &walk_root(name, &path, extra);
        let manifest = if deps {
            format!("[project]\nname = \"{name}\"\ndependencies = [\"lib\"]\n")
        } else {
            "[project]\nname = \"lib\"\n".to_string()
        };
        write(&path, "pyproject.toml", &manifest);
        if deps {
            write(&path, "main.py", "from lib import helper\n\nhelper()\n");
        } else {
            write(&path, "lib.py", "def helper():\n    return 1\n");
        }
    }
    write(
        &vault,
        ".loci/vault.toml",
        &format!("schema = 1\nid = \"x\"\n{vault_extra}\n{roots}"),
    );
    write(&vault, "Home.md", "# Home\n");
    Collision { _dir: dir, vault }
}

fn collisions(snapshot: &AnalysisResult) -> Vec<(Option<&str>, &str)> {
    snapshot
        .diagnostics()
        .iter()
        .filter(|d| d.code == "root-name-collision")
        .map(|d| (d.file.as_deref(), d.message.as_str()))
        .collect()
}

/// The symbols that the references of `path` resolve to.
fn resolved_in<'a>(snapshot: &'a AnalysisResult, path: &str) -> Vec<&'a str> {
    snapshot
        .references()
        .iter()
        .filter(|r| r.path == path)
        .filter_map(|r| match &r.outcome {
            ReferenceOutcome::Resolved { target, .. } => Some(target.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn without_an_alias_the_collision_drops_the_link_and_names_the_declaring_root() {
    let ws = collision("", "");
    let snapshot = snapshot(&ws.vault);
    let found = collisions(&snapshot);
    // One diagnostic for each declaring root, each with a path inside that root.
    let files: Vec<_> = found.iter().map(|(f, _)| *f).collect();
    assert_eq!(
        files,
        [Some("app/pyproject.toml"), Some("app2/pyproject.toml")]
    );
    assert!(found[0].1.contains("one, two"), "{}", found[0].1);
    assert!(!snapshot.input_complete());
    assert!(
        !resolved_in(&snapshot, "app/main.py")
            .iter()
            .any(|s| s.contains("helper")),
        "{:?}",
        resolved_in(&snapshot, "app/main.py")
    );
}

#[test]
fn a_vault_alias_settles_the_name_for_every_root() {
    let ws = collision("[dependency_aliases]\nlib = \"one\"\n", "");
    let snapshot = snapshot(&ws.vault);
    assert!(
        collisions(&snapshot).is_empty(),
        "{:?}",
        snapshot.diagnostics()
    );
    assert!(snapshot.input_complete());
    for app in ["app/main.py", "app2/main.py"] {
        let symbols = resolved_in(&snapshot, app);
        assert!(
            symbols.iter().any(|s| s.contains("one/lib/helper")),
            "{app}: {symbols:?}"
        );
    }
}

#[test]
fn a_root_alias_settles_the_name_for_that_root_only() {
    let ws = collision("", "dependency_aliases = { lib = \"two\" }");
    let snapshot = snapshot(&ws.vault);
    // `app` has the alias. `app2` has none, so it still collides.
    let files: Vec<_> = collisions(&snapshot).iter().map(|(f, _)| *f).collect();
    assert_eq!(files, [Some("app2/pyproject.toml")]);
    let symbols = resolved_in(&snapshot, "app/main.py");
    assert!(
        symbols.iter().any(|s| s.contains("two/lib/helper")),
        "{symbols:?}"
    );
}

#[test]
fn an_alias_to_a_name_that_is_no_root_refuses_the_vault() {
    let ws = collision("[dependency_aliases]\nlib = \"nowhere\"\n", "");
    let error = prepare_error(&ws.vault);
    assert!(error.contains("nowhere"), "{error}");
}

// ---- Part B: overlap ----

/// A root `outer` that holds the folder `inner`, and the root `inner` at that folder.
fn nested(inner_name: &str, via_link: bool) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let outer = base.join("outer");
    write(&outer, "top.md", "# Top\n");
    write(&outer, "inner/deep.md", "# Deep\n");
    write(&outer, "inner/code.py", "x = 1\n");
    let inner_path = if via_link {
        let link = base.join("link-to-inner");
        std::os::unix::fs::symlink(outer.join("inner"), &link).unwrap();
        link
    } else {
        outer.join("inner")
    };
    write(
        &vault,
        ".loci/vault.toml",
        &format!(
            "schema = 1\nid = \"x\"\n{}{}",
            walk_root("outer", &outer, ""),
            walk_root(inner_name, &inner_path, "")
        ),
    );
    write(&vault, "Home.md", "# Home\n");
    (dir, vault)
}

fn paths(snapshot: &AnalysisResult) -> Vec<&str> {
    let mut all: Vec<&str> = snapshot
        .documents()
        .iter()
        .map(|d| d.path.as_str())
        .collect();
    all.sort_unstable();
    all
}

fn overlaps(snapshot: &AnalysisResult) -> Vec<&str> {
    snapshot
        .diagnostics()
        .iter()
        .filter(|d| d.code == "root-overlap")
        .map(|d| d.message.as_str())
        .collect()
}

#[test]
fn a_nested_root_warns_and_keeps_each_shared_file_in_the_inner_root_only() {
    let (_dir, vault) = nested("inner", false);
    let snapshot = snapshot(&vault);
    let found = overlaps(&snapshot);
    assert_eq!(found.len(), 1, "{:?}", snapshot.diagnostics());
    assert!(
        found[0].contains("inner") && found[0].contains("outer"),
        "{}",
        found[0]
    );
    let warning = snapshot
        .diagnostics()
        .iter()
        .find(|d| d.code == "root-overlap")
        .unwrap();
    assert_eq!(warning.severity.code(), "Warning");
    // The inner root has the shared files. The outer root lost them, and no other file moved.
    assert_eq!(
        paths(&snapshot),
        ["Home.md", "inner/code.py", "inner/deep.md", "outer/top.md"]
    );
    // A warning does not make the input incomplete.
    assert!(snapshot.input_complete(), "{:?}", snapshot.diagnostics());
}

#[test]
fn a_root_reached_by_a_symbolic_link_overlaps_by_its_real_path() {
    let (_dir, vault) = nested("linked", true);
    let snapshot = snapshot(&vault);
    assert_eq!(overlaps(&snapshot).len(), 1, "{:?}", snapshot.diagnostics());
    assert_eq!(
        paths(&snapshot),
        [
            "Home.md",
            "linked/code.py",
            "linked/deep.md",
            "outer/top.md"
        ]
    );
}

#[test]
fn two_roots_with_one_folder_refuse_the_vault_even_by_a_symbolic_link() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let shared = base.join("shared");
    write(&shared, "a.md", "# A\n");
    let link = base.join("link");
    std::os::unix::fs::symlink(&shared, &link).unwrap();
    write(
        &vault,
        ".loci/vault.toml",
        &format!(
            "schema = 1\nid = \"x\"\n{}{}",
            walk_root("one", &shared, ""),
            walk_root("two", &link, "")
        ),
    );
    write(&vault, "Home.md", "# Home\n");
    let error = prepare_error(&vault);
    assert!(error.contains("same folder"), "{error}");
}

#[test]
fn separate_roots_give_no_overlap_warning() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let mut roots = String::new();
    for name in ["a", "b"] {
        write(&base.join(name), "n.md", "# N\n");
        roots += &walk_root(name, &base.join(name), "");
    }
    write(
        &vault,
        ".loci/vault.toml",
        &format!("schema = 1\nid = \"x\"\n{roots}"),
    );
    let snapshot = snapshot(&vault);
    assert!(overlaps(&snapshot).is_empty());
    assert_eq!(paths(&snapshot), ["a/n.md", "b/n.md"]);
}

// ---- Part C: strict by selection ----

fn scippy_index(args: &[&str]) -> Output {
    let mut command = common::scippy();
    command.arg("index").args(args);
    command.output().unwrap()
}

/// A project with a good file in `1_Projects` and a syntax error in `5_Archive`.
fn lossy_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "1_Projects/ok.py", "def f():\n    return 1\n");
    write(&root, "5_Archive/bad.py", "def broken(:\n");
    write(&root, "5_Archive2/fine.py", "def g():\n    return 2\n");
    (dir, root)
}

fn json_run(root: &Path, db: &Path, scope: &[&str]) -> (Output, Option<Value>) {
    let scip = db.with_extension("scip");
    let mut args = vec![root.to_str().unwrap(), "--json", "--metalayer"];
    args.push(db.to_str().unwrap());
    args.extend(["-o", scip.to_str().unwrap()]);
    for prefix in scope {
        args.extend(["--strict-scope", prefix]);
    }
    let output = scippy_index(&args);
    let value = serde_json::from_slice(&output.stdout).ok();
    (output, value)
}

#[test]
fn a_selection_without_lost_input_passes_and_the_run_flag_stays_honest() {
    let (dir, root) = lossy_project();
    let db = dir.path().join("layer.sqlite");
    let (output, value) = json_run(&root, &db, &["1_Projects"]);
    // The run finished: exit 3 because the run lost input elsewhere.
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let value = value.unwrap();
    assert_eq!(value["input_complete"], false);
    let scope = &value["value"]["strict_scope"];
    assert_eq!(scope["complete"], true, "{value}");
    assert_eq!(scope["prefixes"][0], "1_Projects");
    // The database holds the revision. The lost file stays in it.
    assert!(db.is_file());
}

#[test]
fn a_selection_with_a_lost_file_refuses_and_names_it() {
    let (dir, root) = lossy_project();
    let db = dir.path().join("layer.sqlite");
    let (output, _) = json_run(&root, &db, &["5_Archive"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("5_Archive/bad.py"), "{stderr}");
    assert!(!stderr.contains("5_Archive2"), "{stderr}");
    // A refused run opens no database.
    assert!(!db.exists());
}

#[test]
fn a_prefix_matches_whole_segments_and_a_second_prefix_adds_to_the_selection() {
    let (dir, root) = lossy_project();
    let db = dir.path().join("layer.sqlite");
    // `5_Archive2` is a sibling of the folder with the lost file.
    let (output, _) = json_run(&root, &db, &["5_Archive2"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let (output, _) = json_run(
        &root,
        &dir.path().join("two.sqlite"),
        &["5_Archive2", "5_Archive"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn a_name_that_is_not_utf8_is_a_loss_at_its_folder() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let (dir, root) = lossy_project();
    // A file with a name that is not UTF-8 has no path. Its loss lies at the parent folder.
    let name = OsStr::from_bytes(b"1_Projects/bad\xff.py");
    fs::write(root.join(name), "x = 1\n").unwrap();
    let db = dir.path().join("layer.sqlite");
    let (output, _) = json_run(&root, &db, &["1_Projects"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("non-utf8-path"), "{stderr}");
    // A selection outside the folder does not overlap the loss. The lost file in `5_Archive`
    // is outside it too.
    let (output, _) = json_run(&root, &dir.path().join("two.sqlite"), &["5_Archive2"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
}

#[test]
fn a_loss_with_no_path_applies_to_every_selection() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let (dir, root) = lossy_project();
    // A name at the project root has no valid parent path, so its loss lies in the run.
    fs::write(root.join(OsStr::from_bytes(b"bad\xff.py")), "x = 1\n").unwrap();
    let db = dir.path().join("layer.sqlite");
    let (output, _) = json_run(&root, &db, &["1_Projects"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("non-utf8-path") && stderr.contains("no path"),
        "{stderr}"
    );
}

#[test]
fn strict_alone_still_refuses_for_lost_input_anywhere() {
    let (dir, root) = lossy_project();
    let output = scippy_index(&[
        root.to_str().unwrap(),
        "--strict",
        "-o",
        dir.path().join("a.scip").to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn a_bad_prefix_is_a_usage_error() {
    let (dir, root) = lossy_project();
    let output = scippy_index(&[
        root.to_str().unwrap(),
        "--strict-scope",
        "../x",
        "-o",
        dir.path().join("a.scip").to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn the_read_side_check_takes_the_same_selection() {
    let (dir, root) = lossy_project();
    let db = dir.path().join("layer.sqlite");
    let (output, _) = json_run(&root, &db, &[]);
    assert_eq!(output.status.code(), Some(3));
    let check = |scope: &str| {
        let output = common::scippy()
            .args(["metalayer", "check", "--db"])
            .arg(&db)
            .args(["--project-root"])
            .arg(&root)
            .args(["--strict-scope", scope, "--json"])
            .output()
            .unwrap();
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        (output.status.code(), value)
    };
    let (code, value) = check("1_Projects");
    assert_eq!(code, Some(0), "{value}");
    assert_eq!(value["value"]["strict_scope"]["complete"], true);
    let (code, value) = check("5_Archive");
    assert_eq!(code, Some(3), "{value}");
    assert_eq!(
        value["value"]["strict_scope"]["lost_files"][0]["path"],
        "5_Archive/bad.py"
    );
    // The revision keeps its run-wide flag.
    let mut layer = Metalayer::open_read_only(&db).unwrap();
    assert!(!layer.view().unwrap().unwrap().revision().input_complete);
}

#[test]
fn the_strict_scope_json_keeps_lost_files_and_diagnostics_and_adds_losses() {
    let (dir, root) = lossy_project();
    let db = dir.path().join("layer.sqlite");
    let (output, _) = json_run(&root, &db, &[]);
    assert_eq!(output.status.code(), Some(3));
    let output = common::scippy()
        .args(["metalayer", "check", "--db"])
        .arg(&db)
        .args(["--project-root"])
        .arg(&root)
        .args(["--strict-scope", "5_Archive", "--json"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let scope = &value["value"]["strict_scope"];
    assert_eq!(scope["complete"], false, "{value}");
    assert_eq!(scope["lost_files"][0]["path"], "5_Archive/bad.py");
    assert_eq!(scope["lost_files"][0]["status"], "failed");
    assert!(scope["diagnostics"].is_array(), "{value}");
    assert_eq!(scope["losses"][0]["path"], "5_Archive/bad.py");
    assert_eq!(scope["losses"][0]["reason"], "syntax-error");
}

// ---- Review fixes: the flags, the refusal envelope, the recorded flag ----

#[test]
fn strict_and_strict_scope_are_a_usage_error() {
    let (dir, root) = lossy_project();
    let scip = dir.path().join("a.scip");
    let output = scippy_index(&[
        root.to_str().unwrap(),
        "--strict",
        "--strict-scope",
        "1_Projects",
        "-o",
        scip.to_str().unwrap(),
    ]);
    // `--strict` alone would refuse this project. A selection must not weaken it silently.
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!scip.exists(), "a usage error writes no file");
}

#[test]
fn the_two_root_flags_are_a_usage_error() {
    let (dir, root) = lossy_project();
    let output = scippy_index(&[
        root.to_str().unwrap(),
        "--project-root-only",
        "--roots-links-only",
        "-o",
        dir.path().join("a.scip").to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn a_refused_selection_json_error_carries_the_losses() {
    let (dir, root) = lossy_project();
    let db = dir.path().join("layer.sqlite");
    let (output, value) = json_run(&root, &db, &["5_Archive"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let value = value.expect("a refused --json run prints an envelope");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["kind"], "incomplete");
    let scope = &value["error"]["strict_scope"];
    assert_eq!(scope["complete"], false, "{value}");
    assert_eq!(scope["prefixes"][0], "5_Archive");
    assert_eq!(scope["lost_files"][0]["path"], "5_Archive/bad.py");
    assert_eq!(scope["losses"][0]["path"], "5_Archive/bad.py");
    assert_eq!(scope["losses"][0]["reason"], "syntax-error");
    assert!(!db.exists(), "a refusal opens no database");
    // A refusal of plain `--strict` has no selection, so the envelope has no such key.
    let scip = dir.path().join("b.scip");
    let output = scippy_index(&[
        root.to_str().unwrap(),
        "--strict",
        "--json",
        "-o",
        scip.to_str().unwrap(),
    ]);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["kind"], "incomplete");
    assert!(value["error"].get("strict_scope").is_none(), "{value}");
}

/// The `strict` flag that the revision of a run records.
fn recorded_strict(db: &Path) -> bool {
    let output = common::scippy()
        .args(["metalayer", "show", "--json", "--db"])
        .arg(db)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    value["value"]["strict"].as_bool().unwrap()
}

#[test]
fn a_selection_of_the_whole_project_records_strict() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "a/ok.py", "def f():\n    return 1\n");
    for (scope, strict) in [(".", true), ("./", true), ("a", false)] {
        let db = dir.path().join(format!("layer-{}.sqlite", scope.len()));
        let (output, _) = json_run(&root, &db, &[scope]);
        assert_eq!(output.status.code(), Some(0), "{scope}: {output:?}");
        assert_eq!(recorded_strict(&db), strict, "{scope}");
    }
}

#[test]
fn a_selection_of_the_whole_project_refuses_as_strict_does() {
    let (dir, root) = lossy_project();
    let db = dir.path().join("layer.sqlite");
    let (output, _) = json_run(&root, &db, &["."]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!db.exists());
}

#[cfg(unix)]
#[test]
fn a_selection_does_not_list_the_pathless_diagnostic_of_another_folder() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    for (folder, name) in [("a", &b"bad\xff.py"[..]), ("c", &b"bad\xfe.py"[..])] {
        fs::create_dir_all(root.join(folder)).unwrap();
        fs::write(root.join(folder).join(OsStr::from_bytes(name)), "x = 1\n").unwrap();
    }
    write(&root, "b/ok.py", "def f():\n    return 1\n");
    let scip = dir.path().join("a.scip");
    let run = |scope: &str| {
        let output = scippy_index(&[
            root.to_str().unwrap(),
            "--strict-scope",
            scope,
            "--json",
            "-o",
            scip.to_str().unwrap(),
        ]);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        (output, value)
    };
    // The folder `a` lost a name: the run refuses, as before.
    let (output, value) = run("a");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("lost input at a (non-utf8-path)"),
        "{stderr}"
    );
    assert!(!stderr.contains("lost input at c"), "{stderr}");
    assert!(!stderr.contains("applies to every selection"), "{stderr}");
    let scope = &value["error"]["strict_scope"];
    assert_eq!(scope["diagnostics"].as_array().unwrap().len(), 0, "{value}");
    assert_eq!(scope["losses"].as_array().unwrap().len(), 1, "{value}");
    assert_eq!(scope["losses"][0]["path"], "a");
    // The folder `b` lost nothing: the run passes, and it lists nothing.
    let (output, value) = run("b");
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let scope = &value["value"]["strict_scope"];
    assert_eq!(scope["complete"], true, "{value}");
    assert_eq!(scope["diagnostics"].as_array().unwrap().len(), 0, "{value}");
}
