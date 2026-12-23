//! An incremental publish gives the export of a full publish, for each kind of edit.

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Index the project into the database. Return the standard error stream, which holds the
/// stage lines of the publish.
fn index(root: &Path, scratch: &Path, database: &Path) -> String {
    let output = common::scippy()
        .env("SCIPPY_SHARD_LOG", "1")
        .args([
            "index",
            root.to_str().unwrap(),
            "--output",
            scratch.join("index.scip").to_str().unwrap(),
            "--metalayer",
            database.to_str().unwrap(),
            "--no-identity",
        ])
        .output()
        .unwrap();
    assert!(
        common::finished(&output),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The export of the database, without the fields that name the revision or the run.
fn export(database: &Path) -> Value {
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
    let mut envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    let value = envelope["value"].as_object_mut().unwrap();
    value.remove("revision");
    value.remove("created_at");
    envelope["value"].take()
}

/// A name and an edit of the project.
type Step = (&'static str, Box<dyn Fn(&Path)>);

fn project(scratch: &Path) -> PathBuf {
    let root = scratch.join("project");
    write(
        &root,
        "lib.py",
        "def helper(x):\n    return x + 1\n\n\nclass Box:\n    def open(self):\n        return helper(1)\n",
    );
    write(
        &root,
        "app.py",
        "from lib import Box, helper\n\n\ndef run():\n    box = Box()\n    return helper(box.open())\n",
    );
    write(&root, "util.py", "def tool():\n    return 7\n");
    write(
        &root,
        "notes/one.md",
        "# One\n\nSee [[two]] and [[lib.py]].\n",
    );
    write(&root, "notes/two.md", "# Two\n\nBack to [[one]].\n");
    root
}

#[test]
#[ignore = "slow: runs in opt:slow"]
fn each_kind_of_edit_publishes_the_export_of_a_full_publish() {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let root = project(&base);
    let live = base.join("live.sqlite");
    index(&root, &base, &live);
    let steps: Vec<Step> = vec![
        (
            "edit",
            Box::new(|r| {
                write(
                    r,
                    "app.py",
                    "from lib import Box, helper\n\n\ndef run():\n    return helper(2)\n",
                );
            }),
        ),
        (
            "add",
            Box::new(|r| {
                write(
                    r,
                    "extra.py",
                    "from lib import helper\n\n\ndef more():\n    return helper(3)\n",
                );
                write(r, "notes/three.md", "# Three\n\n[[one]] [[extra.py]]\n");
            }),
        ),
        (
            "remove",
            Box::new(|r| {
                fs::remove_file(r.join("util.py")).unwrap();
                fs::remove_file(r.join("notes/two.md")).unwrap();
            }),
        ),
        (
            "rename",
            Box::new(|r| {
                fs::rename(r.join("lib.py"), r.join("lib2.py")).unwrap();
            }),
        ),
        (
            "edit of a declaration that another file uses",
            Box::new(|r| {
                write(
                    r,
                    "lib2.py",
                    "def helper(x, y=0):\n    return x + y\n\n\nclass Box:\n    pass\n",
                );
            }),
        ),
    ];
    for (n, (name, step)) in steps.iter().enumerate() {
        step(&root);
        let log = index(&root, &base, &live);
        assert!(
            log.contains("stage publish delta_delete"),
            "{name}: the publish was not incremental\n{log}"
        );
        let fresh = base.join(format!("fresh{n}.sqlite"));
        let log = index(&root, &base, &fresh);
        assert!(!log.contains("stage publish delta_delete"), "{name}");
        assert_eq!(export(&live), export(&fresh), "{name}");
    }
}
