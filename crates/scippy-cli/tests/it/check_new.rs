//! `metalayer check` walks the project as a run does: a file that a run would read and the index
//! lacks makes the index stale, and directly after a run the index is fresh.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::common;

struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let project = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(project.root()).unwrap();
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn database(&self) -> PathBuf {
        self.dir.path().join("layer.sqlite")
    }

    fn index(&self) {
        let scip = self.dir.path().join("index.scip");
        index(&self.root(), &scip, &self.database(), &[]);
    }

    /// The exit code of `check`, and the envelope that it prints.
    fn check(&self) -> (i32, Value) {
        check(&self.database())
    }

    /// The check lists exactly `paths` as new, and the next run makes the index fresh again.
    fn assert_new(&self, paths: &[&str]) {
        let (code, envelope) = self.check();
        assert_eq!(code, 3, "{envelope}");
        assert_eq!(envelope["value"]["new"], serde_json::json!(paths));
        self.index();
        assert_fresh(&self.database());
    }
}

fn index(root: &Path, scip: &Path, database: &Path, options: &[&str]) {
    let output = common::scippy()
        .arg("index")
        .arg(root)
        .arg("--output")
        .arg(scip)
        .arg("--metalayer")
        .arg(database)
        .args(options)
        .output()
        .unwrap();
    assert!(common::finished(&output), "{}: {output:?}", root.display());
}

fn check(database: &Path) -> (i32, Value) {
    let output = common::scippy()
        .args(["metalayer", "check", "--json", "--db"])
        .arg(database)
        .output()
        .unwrap();
    let envelope = serde_json::from_slice(&output.stdout).unwrap();
    (output.status.code().unwrap(), envelope)
}

fn assert_fresh(database: &Path) {
    let (code, envelope) = check(database);
    assert_eq!(code, 0, "{envelope}");
}

#[test]
fn a_new_note_or_source_file_makes_the_index_stale() {
    let project = Project::new(&[
        ("a/home.md", "[[Target]] and [[Nickname]]\n"),
        ("app.py", "x = 1\n"),
        (".gitignore", "gone/\n"),
    ]);
    project.index();
    assert_fresh(&project.database());

    project.write("b/Target.md", "# Target\n");
    project.assert_new(&["b/Target.md"]);
    project.write("c/other.md", "---\naliases: [Nickname]\n---\n");
    project.assert_new(&["c/other.md"]);
    project.write("lib/util.py", "y = 2\n");
    project.assert_new(&["lib/util.py"]);

    project.write("gone/hidden.md", "# Hidden\n");
    assert_fresh(&project.database());
}

#[test]
fn the_first_file_of_a_language_is_new() {
    let project = Project::new(&[("app.py", "x = 1\n")]);
    project.index();
    project.write("notes/first.md", "# First\n");
    project.assert_new(&["notes/first.md"]);
}

#[test]
fn an_edit_that_breaks_the_settings_is_stale_and_no_failure() {
    let project = Project::new(&[("scippy.toml", ""), ("app.py", "x = 1\n")]);
    project.index();
    project.write("scippy.toml", "[unknown]\n");
    let (code, envelope) = project.check();
    assert_eq!(code, 3, "{envelope}");
    assert_eq!(
        envelope["value"]["changed"],
        serde_json::json!(["scippy.toml"])
    );
    // An empty `new` is no answer here, and the value says so.
    let error = envelope["value"]["walk_error"].as_str().unwrap();
    assert!(error.contains("scippy.toml"), "{envelope}");
}

#[test]
fn a_new_manifest_makes_the_index_stale() {
    let project = Project::new(&[
        ("libs/src/mylib/__init__.py", "def f():\n    pass\n"),
        ("app/main.py", "from mylib import f\nf()\n"),
        ("go/a.go", "package a\n"),
        ("rs/src/lib.rs", "pub fn f() {}\n"),
    ]);
    project.index();
    assert_fresh(&project.database());

    for (path, text) in [
        (
            "libs/pyproject.toml",
            "[project]\nname = \"mylib\"\nversion = \"1\"\n",
        ),
        ("go/go.mod", "module example.com/a\n"),
        ("rs/Cargo.toml", "[package]\nname = \"rs\"\n"),
        // A manifest at the root of a pack that names none there.
        ("Cargo.toml", "[workspace]\n"),
    ] {
        project.write(path, text);
        let (code, envelope) = project.check();
        assert_eq!(code, 3, "{path}: {envelope}");
        let value = &envelope["value"];
        let listed = |key: &str| {
            let list = value[key].as_array().unwrap();
            list.iter().any(|p| p == path)
        };
        assert!(listed("new") || listed("changed"), "{path}: {envelope}");
        project.index();
        assert_fresh(&project.database());
    }
}

/// A run records such a manifest with no hash, and it is no change while it stays as it is.
#[cfg(unix)]
#[test]
fn a_manifest_that_cannot_be_read_leaves_the_index_fresh() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::new(&[
        ("app.py", "x = 1\n"),
        ("pyproject.toml", "[project]\n"),
        ("sub/pyproject.toml", "[project]\n"),
    ]);
    let manifests = ["pyproject.toml", "sub/pyproject.toml"].map(|m| project.root().join(m));
    let mode = |mode| {
        for manifest in &manifests {
            fs::set_permissions(manifest, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    mode(0o000);
    // An administrator reads them anyway.
    if fs::read(&manifests[0]).is_ok() {
        return;
    }
    project.index();
    assert_fresh(&project.database());
    mode(0o644);
    let (code, envelope) = project.check();
    assert_eq!(code, 3, "{envelope}");
}

#[test]
fn a_project_root_that_is_not_there_is_a_bad_argument() {
    let project = Project::new(&[]);
    project.index();
    let output = common::scippy()
        .args(["metalayer", "check", "--json", "--db"])
        .arg(project.database())
        .arg("--project-root")
        .arg(project.dir.path().join("nowhere"))
        .output()
        .unwrap();
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["error"]["kind"], "bad-argument", "{envelope}");
}

/// The walk fails on a new ignore file, and nothing that the index records changed. A changed or
/// missing SCIP file, and a loss inside the selection, are reported all the same.
#[cfg(unix)]
#[test]
fn a_walk_that_fails_hides_no_scip_file_and_no_loss() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::new(&[("sub/a.md", "# A\n")]);
    fs::write(project.root().join("sub/bad.md"), b"\xff\n").unwrap();
    project.index();
    project.write("sub/.gitignore", "x\n");
    let ignore = project.root().join("sub/.gitignore");
    fs::set_permissions(&ignore, fs::Permissions::from_mode(0o000)).unwrap();
    // An administrator reads it anyway.
    if fs::read(&ignore).is_ok() {
        return;
    }
    let scip = project.dir.path().join("index.scip");
    let check = |args: &[&str]| {
        let output = common::scippy()
            .args(["metalayer", "check", "--json", "--db"])
            .arg(project.database())
            .args(args)
            .output()
            .unwrap();
        let warning = String::from_utf8_lossy(&output.stderr).into_owned();
        let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(3), "{args:?}: {envelope}");
        assert_eq!(envelope["value"]["fresh"], false, "{envelope}");
        assert!(envelope["value"]["walk_error"].is_string(), "{envelope}");
        assert!(warning.contains(".gitignore"), "{warning}");
        envelope["value"].clone()
    };
    let value = check(&["--strict-scope", "sub"]);
    assert_eq!(value["strict_scope"]["complete"], false, "{value}");
    fs::write(&scip, "other").unwrap();
    let value = check(&["--scip", scip.to_str().unwrap()]);
    assert_eq!(value["scip"]["state"], "changed", "{value}");
    fs::remove_file(&scip).unwrap();
    let value = check(&["--scip", scip.to_str().unwrap()]);
    assert_eq!(value["scip"]["state"], "missing", "{value}");
}

#[test]
fn a_scip_file_inside_the_project_is_not_new() {
    let project = Project::new(&[("app.py", "x = 1\n")]);
    let scip = project.root().join("out.md");
    index(&project.root(), &scip, &project.database(), &[]);
    let output = common::scippy()
        .args(["metalayer", "check", "--db"])
        .arg(project.database())
        .arg("--scip")
        .arg(&scip)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

/// A run would fail, and nothing that the index records changed: the check says why.
#[cfg(unix)]
#[test]
fn a_new_ignore_file_that_cannot_be_read_fails_the_check() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::new(&[("sub/a.md", "# A\n")]);
    project.index();
    project.write("sub/.gitignore", "x\n");
    let ignore = project.root().join("sub/.gitignore");
    fs::set_permissions(&ignore, fs::Permissions::from_mode(0o000)).unwrap();
    // An administrator reads it anyway.
    if fs::read(&ignore).is_ok() {
        return;
    }
    let (code, envelope) = project.check();
    assert_eq!(code, 1, "{envelope}");
    assert_eq!(envelope["error"]["kind"], "prepare", "{envelope}");
}

/// The limit options of `index`: the check applies none, so what a run skipped is not new.
const OPTIONS: [&[&str]; 3] = [
    &[],
    &["--max-file-bytes", "60"],
    &["--max-total-bytes", "100"],
];

#[test]
fn every_fixture_is_fresh_directly_after_a_run() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Each folder is one project that holds the files of all its fixtures.
    let projects = [
        "crates/scippy-cli/tests/fixtures",
        "languages/notes/fixtures",
        "packs/go/fixtures",
        "packs/python/fixtures",
        "packs/rust/fixtures",
    ]
    .map(|fixtures| repository.join(fixtures));
    let out = tempfile::tempdir().unwrap();
    for (number, project) in projects.iter().enumerate() {
        for (option, options) in OPTIONS.iter().enumerate() {
            let scip = out.path().join(format!("{number}-{option}.scip"));
            let database = out.path().join(format!("{number}-{option}.sqlite"));
            index(project, &scip, &database, options);
            let (code, envelope) = check(&database);
            let value = &envelope["value"];
            assert_eq!(
                (code, &value["new"]),
                (0, &serde_json::json!([])),
                "{}: {options:?}: {envelope}",
                project.display()
            );
        }
    }
}

/// Files that a run sees and does not index, and its output files inside the project.
#[cfg(unix)]
#[test]
fn what_a_run_skips_or_writes_is_not_new() {
    use std::os::unix::ffi::OsStrExt;

    let large = "x = 1\n".repeat(200_000);
    let large_manifest = format!("[project]\n# {large}");
    let project = Project::new(&[
        ("app.py", "x = 1\n"),
        ("large.py", &large),
        ("pkg/mod.py", "x = 1\n"),
        ("pkg/mod/__init__.py", "x = 1\n"),
        ("note.md", "# Note\n"),
        // Manifests that do not parse, and one larger than every limit of a source file.
        ("pyproject.toml", "[project\n"),
        ("pkg/pyproject.toml", "not toml"),
        ("big/pyproject.toml", &large_manifest),
        ("big/go.mod", "module\n"),
        ("big/Cargo.toml", "["),
    ]);
    let root = project.root();
    for manifest in ["pkg/go.mod", "pkg/Cargo.toml", "pkg/mod/pyproject.toml"] {
        fs::write(root.join(manifest), b"\xff\n").unwrap();
    }
    fs::write(root.join("latin.md"), b"\xff\n").unwrap();
    fs::write(root.join(std::ffi::OsStr::from_bytes(b"name\xff.md")), "").unwrap();
    std::os::unix::fs::symlink("note.md", root.join("link.md")).unwrap();
    let database = root.join("layer.sqlite");
    for options in OPTIONS {
        // The second run finds the output files of the first one.
        for _ in 0..2 {
            index(&root, &root.join("index.scip"), &database, options);
            assert_fresh(&database);
        }
    }
}

/// A second working copy of the repository inside the project is no part of it.
#[test]
fn opening_and_closing_a_lane_leaves_the_index_fresh() {
    let project = Project::new(&[("app.py", "x = 1\n"), ("home.md", "# Home\n")]);
    project.index();
    project.write(".workspaces/lane/.jj/repo", "../../../.jj/repo");
    project.write(".workspaces/lane/.gitignore", "x\n");
    project.write(".workspaces/lane/pyproject.toml", "[project]\n");
    project.write(".workspaces/lane/app.py", "x = 1\n");
    assert_fresh(&project.database());
    project.index();
    assert_fresh(&project.database());
    fs::remove_dir_all(project.root().join(".workspaces")).unwrap();
    assert_fresh(&project.database());
}
