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
    let project = Project::new(&[
        ("app.py", "x = 1\n"),
        ("large.py", &large),
        ("pkg/mod.py", "x = 1\n"),
        ("pkg/mod/__init__.py", "x = 1\n"),
        ("note.md", "# Note\n"),
    ]);
    let root = project.root();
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
