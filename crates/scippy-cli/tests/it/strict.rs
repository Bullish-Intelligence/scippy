//! `--strict` and `--strict-scope`: a run refuses for lost input, or only for lost input inside a
//! selection. A refused run keeps the earlier output.

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use scippy_core::{InputLoss, LossReason};
use scippy_metalayer::Metalayer;
use serde_json::Value;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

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
        value["value"]["strict_scope"]["losses"][0]["path"],
        "5_Archive/bad.py"
    );
    // The revision keeps its run-wide flag.
    let mut layer = Metalayer::open_read_only(&db).unwrap();
    assert!(!layer.view().unwrap().unwrap().revision().input_complete);
}

#[test]
fn the_strict_scope_json_has_lost_files_diagnostics_and_losses() {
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
    // A file with a syntax error keeps the facts that the parser found, so it is no lost file.
    assert_eq!(scope["lost_files"].as_array().unwrap().len(), 0, "{value}");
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

fn revision(database: &Path) -> (i64, bool) {
    let mut layer = Metalayer::open_read_only(database).unwrap();
    let view = layer.view().unwrap().unwrap();
    (view.revision().id, view.revision().input_complete)
}

#[test]
fn a_strict_run_after_a_publication_keeps_the_previous_revision_and_scip_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "lib.py", "def f():\n    return 1\n");
    let output = dir.path().join("index.scip");
    let database = dir.path().join("layer.sqlite");
    let index = |extra: &[&str]| {
        let mut args = vec![root.to_str().unwrap(), "--json", "-o"];
        args.extend([output.to_str().unwrap(), "--metalayer"]);
        args.push(database.to_str().unwrap());
        args.extend(extra);
        scippy_index(&args)
    };
    let first = index(&["--strict"]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let scip = fs::read(&output).unwrap();
    assert_eq!(revision(&database), (1, true));

    // The file breaks. The strict run refuses and keeps both outputs.
    write(&root, "lib.py", "def broken(:\n");
    let second = index(&["--strict"]);
    assert_eq!(second.status.code(), Some(1), "{second:?}");
    assert_eq!(fs::read(&output).unwrap(), scip);
    assert_eq!(revision(&database), (1, true));

    // A run that is not strict finishes with exit 3 and records the loss.
    let third = index(&[]);
    assert_eq!(third.status.code(), Some(3), "{third:?}");
    let value: Value = serde_json::from_slice(&third.stdout).unwrap();
    assert_eq!(value["input_complete"], false, "{value}");
    assert_eq!(revision(&database), (2, false));
    let mut layer = Metalayer::open_read_only(&database).unwrap();
    let stored = layer.view().unwrap().unwrap().lost_input().unwrap();
    assert_eq!(
        stored,
        [InputLoss::at_text("lib.py", LossReason::SyntaxError)]
    );
}

/// A refusal writes no output file. The trace file is output.
#[test]
fn a_refused_run_writes_no_trace_file_and_a_passing_run_writes_it() {
    let (dir, root) = lossy_project();
    write(&root, "use.py", "x = 1\ny = x\n");
    let trace = dir.path().join("trace.tsv");
    let output = dir.path().join("index.scip");
    let index = |strict: bool| {
        let mut args = vec![root.to_str().unwrap(), "-o", output.to_str().unwrap()];
        args.extend(["--trace", trace.to_str().unwrap()]);
        if strict {
            args.push("--strict");
        }
        scippy_index(&args).status.code()
    };
    fs::write(&trace, "old trace\n").unwrap();
    assert_eq!(index(true), Some(1));
    assert_eq!(fs::read_to_string(&trace).unwrap(), "old trace\n");
    assert!(!output.exists());

    // The same run with no trace file of its own does not create one.
    fs::remove_file(&trace).unwrap();
    assert_eq!(index(true), Some(1));
    assert!(!trace.exists());

    // A run that passes writes the trace.
    assert_eq!(index(false), Some(3));
    assert!(!fs::read_to_string(&trace).unwrap().is_empty());
    assert!(output.exists());
}

/// No pack has extra roots now, so the two root flags change no file. The run still records them.
#[test]
fn the_envelope_and_the_revision_record_the_root_flags() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "a.py", "x = 1\n");
    let db = dir.path().join("layer.sqlite");
    let scip = dir.path().join("index.scip");
    for (flag, project_only, links_only) in [
        (Some("--project-root-only"), true, false),
        (None, false, false),
        (Some("--roots-links-only"), false, true),
    ] {
        let mut args = vec![root.to_str().unwrap(), "--json", "-o"];
        args.extend([scip.to_str().unwrap(), "--metalayer", db.to_str().unwrap()]);
        args.extend(flag);
        let output = scippy_index(&args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let run: Value = serde_json::from_slice(&output.stdout).unwrap();
        let shown = common::scippy()
            .args(["metalayer", "show", "--json", "--db"])
            .arg(&db)
            .output()
            .unwrap();
        let shown: Value = serde_json::from_slice(&shown.stdout).unwrap();
        for value in [&run["value"], &shown["value"]] {
            assert_eq!(value["project_root_only"], project_only, "{flag:?}");
            assert_eq!(value["roots_links_only"], links_only, "{flag:?}");
        }
    }
}
