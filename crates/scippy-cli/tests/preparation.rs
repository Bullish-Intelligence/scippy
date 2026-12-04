//! A malformed vault manifest fails preparation (defect R02, difference D2).
//!
//! Main at 6c1ad31b gave three different results for one invalid manifest, by the files of the
//! project: with no other file, exit 0 and `input_complete: true`; with `private.py` and
//! `--strict`, exit 0 and a published revision; with `private.py` and `n.md`, exit 3 and the
//! diagnostic `vault-manifest-invalid`. Now the run fails before it reads or writes any output,
//! with the same error for every set of files.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use scippy_metalayer::Metalayer;

/// The ignore list that the manifest names does not exist.
const INVALID: &str = "schema = 1\nid = \"x\"\n[policy]\nignore_file = \"missing\"\n";
const VALID: &str = "schema = 1\nid = \"x\"\n";

fn project(manifest: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("project");
    write(&root, ".loci/vault.toml", manifest);
    for (name, text) in files {
        write(&root, name, text);
    }
    (dir, root)
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn index(root: &Path, output: &Path, database: &Path) -> Output {
    common::scippy()
        .arg("index")
        .arg(root)
        .arg("--strict")
        .arg("-o")
        .arg(output)
        .arg("--metalayer")
        .arg(database)
        .output()
        .unwrap()
}

fn revision(database: &Path) -> i64 {
    let mut layer = Metalayer::open_read_only(database).unwrap();
    layer.view().unwrap().unwrap().revision().id
}

#[test]
fn an_invalid_manifest_gives_the_same_error_for_every_set_of_files() {
    let shapes: [&[(&str, &str)]; 3] = [
        &[],
        &[("private.py", "x = 1\n")],
        &[("private.py", "x = 1\n"), ("n.md", "# N\n")],
    ];
    let mut errors = Vec::new();
    for files in shapes {
        let (dir, root) = project(INVALID, files);
        let output = dir.path().join("index.scip");
        let database = dir.path().join("layer.sqlite");
        let run = index(&root, &output, &database);
        assert_eq!(run.status.code(), Some(1), "{files:?}: {run:?}");
        // The run read and wrote nothing.
        assert!(!output.exists(), "{files:?}");
        assert!(!database.exists(), "{files:?}");
        let stderr = String::from_utf8_lossy(&run.stderr).replace(root.to_str().unwrap(), "@ROOT@");
        errors.push(stderr);
    }
    assert!(
        errors[0].contains("vault-manifest-invalid"),
        "{}",
        errors[0]
    );
    assert!(errors[0].contains("ignore list"), "{}", errors[0]);
    assert_eq!(errors[0], errors[1]);
    assert_eq!(errors[1], errors[2]);
}

#[test]
fn a_failed_preparation_keeps_the_old_scip_file_and_the_old_revision() {
    let (dir, root) = project(VALID, &[("app.py", "x = 1\n"), ("n.md", "# N\n")]);
    let output = dir.path().join("index.scip");
    let database = dir.path().join("layer.sqlite");
    let first = index(&root, &output, &database);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let scip = fs::read(&output).unwrap();
    let kept = revision(&database);

    // The manifest turns invalid. The strict run fails and touches neither file.
    write(&root, ".loci/vault.toml", INVALID);
    write(&root, "app.py", "x = 2\n");
    let second = index(&root, &output, &database);
    assert_eq!(second.status.code(), Some(1), "{second:?}");
    assert_eq!(fs::read(&output).unwrap(), scip);
    assert_eq!(revision(&database), kept);
}

#[test]
fn a_disabled_pack_does_not_read_its_settings() {
    // The Loci pack is enabled only when `.loci/vault.toml` is a file. Here it is a folder, so
    // the pack is off and nothing reads it. A read would fail.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("project");
    write(&root, "app.py", "x = 1\n");
    fs::create_dir_all(root.join(".loci/vault.toml")).unwrap();
    let output = dir.path().join("index.scip");
    let run = index(&root, &output, &dir.path().join("layer.sqlite"));
    assert_eq!(run.status.code(), Some(0), "{run:?}");
}

/// The fixture `r02_invalid_config` is the case of the defect: an invalid manifest and one
/// Python file, no Markdown file. Main at 6c1ad31b: exit 0, `input_complete: true`, and a SCIP
/// file with the facts of `private.py`. Now: exit 1, the error kind `prepare`, and no file.
#[test]
fn the_fixture_shows_the_old_success_as_a_preparation_error() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("fixture");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../languages/loci/tests/fixtures/r02_invalid_config");
    common::copy_tree(&fixture, &root);
    let output = dir.path().join("index.scip");
    let run = common::scippy()
        .arg("index")
        .arg(&root)
        .arg("-o")
        .arg(&output)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let value: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["kind"], "prepare");
    assert_eq!(
        value["error"]["message"],
        "the loci pack cannot prepare: vault-manifest-invalid: cannot read the ignore list: NotFound"
    );
    assert!(!output.exists());
}
