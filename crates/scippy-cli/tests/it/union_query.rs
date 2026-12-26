//! A member of a value with the type `A | B` has one candidate for each class. The store keeps the
//! reference as ambiguous with every candidate, and `metalayer explain` finds it from each one.
//!
//! The wanted answer has the ambiguity `union` and one occurrence for each candidate in the SCIP
//! file. The tests in `open` of `languages/python/tests/e2e.rs` state that.

use crate::common;

use std::fs;
use std::path::Path;

use serde_json::Value;

const SOURCE: &str = "class A:
    def __init__(self):
        self.items = []


class B:
    def __init__(self):
        self.items = ()


def use(e: A | B):
    return e.items
";

const CANDIDATES: [&str; 2] = [
    "scippy python union . m/A#items.",
    "scippy python union . m/B#items.",
];

fn indexed(root: &Path) -> std::path::PathBuf {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("m.py"), SOURCE).unwrap();
    let output = root.join("out.scip");
    let db = root.join("layer.sqlite");
    let run = common::scippy()
        .args(["index", root.to_str().unwrap(), "--output"])
        .arg(&output)
        .arg("--metalayer")
        .arg(&db)
        .args(["--package-name", "union"])
        .output()
        .unwrap();
    assert!(
        common::finished(&run),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    db
}

fn explain(db: &Path, candidate: &str) -> Value {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_scippy"))
        .args([
            "metalayer",
            "explain",
            "--from",
            "m.py",
            "--to",
            candidate,
            "--json",
            "--db",
        ])
        .arg(db)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn the_store_lists_the_site_for_each_candidate_of_a_union() {
    let dir = tempfile::tempdir().unwrap();
    let db = indexed(dir.path());
    for symbol in CANDIDATES {
        // The store lists the site as an ambiguous reference with both candidates.
        let envelope = explain(&db, symbol);
        let ambiguous = envelope["value"]["ambiguous"].as_array().unwrap();
        assert_eq!(ambiguous.len(), 1, "{symbol}: {envelope:#}");
        let reference = &ambiguous[0]["reference"];
        assert_eq!(reference["outcome"], "ambiguous");
        assert_eq!(reference["ambiguity"], "competing");
        let candidates: Vec<&str> = reference["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["symbol"].as_str().unwrap())
            .collect();
        assert_eq!(candidates, CANDIDATES);
        assert_eq!(ambiguous[0]["line"], 12);
    }
}
