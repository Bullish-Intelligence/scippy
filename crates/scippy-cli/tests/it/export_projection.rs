//! Check the export of a document with no module site (R06) and the reference projection (R09).
//!
//! R06: a root `__init__.py` has no module symbol. Before, `metalayer export` refused it with
//! `export-module`. R09: before, the export dropped `limited` from a resolved reference.

use crate::common;

use std::fs;
use std::path::Path;
use std::process::Output;

use scippy_core::{IndexRequest, KeptBound, PreparedWorkspace, ReferenceOutcome, analyze};
use scippy_metalayer::{Metalayer, PublishOptions};
use scippy_python::PythonPack;
use serde_json::Value;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Run `scippy metalayer <command> --db DB --json` and return the envelope and the exit code.
fn query(db: &Path, command: &str) -> (i32, Value) {
    let out: Output = common::scippy()
        .args(["metalayer", command, "--db"])
        .arg(db)
        .arg("--json")
        .output()
        .unwrap();
    let envelope = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&out.stdout)));
    (out.status.code().unwrap(), envelope)
}

/// Index a project with the CLI, with extra arguments. Return the database path.
fn index(dir: &Path, name: &str, files: &[(&str, &str)], extra: &[&str]) -> std::path::PathBuf {
    let root = dir.join(name);
    for (path, text) in files {
        write(&root, path, text);
    }
    let db = dir.join(format!("{name}.sqlite"));
    let out = common::scippy()
        .arg("index")
        .arg(&root)
        .arg("--output")
        .arg(dir.join(format!("{name}.scip")))
        .arg("--metalayer")
        .arg(&db)
        .args(extra)
        .output()
        .unwrap();
    assert!(
        common::finished(&out),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    db
}

fn export_value(db: &Path) -> Value {
    let (code, envelope) = query(db, "export");
    assert_eq!(code, 0, "{envelope}");
    assert_eq!(envelope["ok"], true, "{envelope}");
    envelope["value"].clone()
}

fn sites_of<'a>(value: &'a Value, file: &str) -> Vec<&'a Value> {
    value["sites"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["file"] == file)
        .collect()
}

#[test]
fn a_root_init_file_has_no_module_site_and_exports() {
    let dir = tempfile::tempdir().unwrap();
    let db = index(dir.path(), "root-init", &[("__init__.py", "x = 1\n")], &[]);
    let value = export_value(&db);
    let sites = sites_of(&value, "__init__.py");
    assert!(sites.iter().all(|s| s["kind"] != "module"), "{sites:?}");
    let x: Vec<_> = sites.iter().filter(|s| s["name"] == "x").collect();
    assert_eq!(x.len(), 1, "{sites:?}");
    assert!(x[0]["container"].is_null(), "{}", x[0]);
    // The read commands show the same file.
    let (code, files) = query(&db, "files");
    assert_eq!(code, 0, "{files}");
    assert_eq!(files["value"]["items"][0]["path"], "__init__.py");
    assert_eq!(files["value"]["items"][0]["status"], "indexed");
    let (code, edges) = query(&db, "edges");
    assert_eq!(code, 0, "{edges}");
}

#[test]
fn an_empty_root_init_file_exports() {
    let dir = tempfile::tempdir().unwrap();
    let db = index(dir.path(), "empty-init", &[("__init__.py", "")], &[]);
    let value = export_value(&db);
    assert!(sites_of(&value, "__init__.py").is_empty());
    assert_eq!(value["files"][0]["path"], "__init__.py");
}

#[test]
fn a_nested_package_and_an_ordinary_module_keep_their_module_site() {
    let dir = tempfile::tempdir().unwrap();
    let db = index(
        dir.path(),
        "nested",
        &[
            ("pyproject.toml", "[project]\nname = \"demo\"\n"),
            ("__init__.py", "x = 1\n"),
            ("pkg/__init__.py", "y = 2\n"),
            ("pkg/sub/__init__.py", "z = 3\n"),
            ("pkg/sub/mod.py", "w = 4\n"),
            ("plain.py", "v = 5\n"),
        ],
        &[],
    );
    let value = export_value(&db);
    for file in [
        "pkg/__init__.py",
        "pkg/sub/__init__.py",
        "pkg/sub/mod.py",
        "plain.py",
    ] {
        let modules: Vec<_> = sites_of(&value, file)
            .into_iter()
            .filter(|s| s["kind"] == "module")
            .collect();
        assert_eq!(modules.len(), 1, "{file}");
        assert!(modules[0]["container"].is_null(), "{file}");
    }
    // The root `__init__.py` has no module site and exports.
    assert!(
        sites_of(&value, "__init__.py")
            .iter()
            .all(|s| s["kind"] != "module")
    );
}

/// The references of the export as `(span start, outcome, limited)`.
fn limited_of(value: &Value) -> Vec<(u64, String, Value)> {
    value["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            assert!(r.get("limited").is_some(), "no limited field: {r}");
            (
                r["span"][0].as_u64().unwrap(),
                r["outcome"].as_str().unwrap().to_owned(),
                r["limited"].clone(),
            )
        })
        .collect()
}

#[test]
fn a_tight_work_limit_exports_limited_on_four_resolved_references() {
    // The R09 reproduction.
    let dir = tempfile::tempdir().unwrap();
    let source = "def f(left, right):\n    left, right = (right, left)\n    return left, right\n";
    let db = index(dir.path(), "r09", &[("a.py", source)], &["--max-work", "1"]);
    let value = export_value(&db);
    let limited: Vec<_> = value["references"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["limited"] == "work")
        .collect();
    assert!(limited.iter().all(|r| r["outcome"] == "resolved"));
    let spans: Vec<(u64, u64)> = limited
        .iter()
        .map(|r| {
            (
                r["span"][0].as_u64().unwrap(),
                r["span"][1].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(spans, [(39, 44), (46, 50), (63, 67), (69, 74)]);
    // The other references have the field with the value null.
    for (_, _, limit) in limited_of(&value) {
        assert!(limit.is_null() || limit == "work");
    }
}

#[test]
fn each_bound_exports_its_stable_name_and_other_outcomes_export_null() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("table");
    let source = "def f(a, b):\n    a, b = (b, a)\n    return a, b, missing\n";
    write(&root, "a.py", source);
    write(&root, "pyproject.toml", "[project]\nname = \"demo\"\n");
    let out = tempfile::tempdir().unwrap();
    let request = IndexRequest::new(&root, out.path().join("index.scip"));
    let mut snapshot = PreparedWorkspace::new(&request, &[&PythonPack])
        .and_then(|workspace| analyze(&workspace, None))
        .unwrap();
    let table = [
        (KeptBound::Work, "work"),
        (KeptBound::QueueLength, "queue-length"),
        (KeptBound::ArenaCells, "arena-cells"),
    ];
    let mut set = Vec::new();
    for reference in snapshot
        .references_mut()
        .iter_mut()
        .filter(|r| matches!(r.outcome, ReferenceOutcome::Resolved { .. }))
    {
        if let Some((bound, name)) = table.get(set.len()) {
            let ReferenceOutcome::Resolved { limit, .. } = &mut reference.outcome else {
                unreachable!("the filter keeps resolved references")
            };
            *limit = Some(*bound);
            set.push((reference.start as u64, *name));
        }
    }
    assert_eq!(
        set.len(),
        table.len(),
        "the fixture has too few resolved references"
    );
    assert!(!snapshot.analysis_exact());
    assert_eq!(snapshot.bounded_references(), table.len());
    let db = dir.path().join("table.sqlite");
    Metalayer::open(&db)
        .unwrap()
        .publish(&snapshot, &PublishOptions::default())
        .unwrap();
    let value = export_value(&db);
    let mut seen = 0;
    for (start, outcome, limited) in limited_of(&value) {
        match set.iter().find(|(s, _)| *s == start) {
            Some((_, name)) => {
                assert_eq!(outcome, "resolved");
                assert_eq!(limited, *name);
                seen += 1;
            }
            None => assert!(limited.is_null(), "{start} {outcome}"),
        }
    }
    assert_eq!(seen, table.len());
    assert!(
        value["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["outcome"] == "unresolved" && r["limited"].is_null())
    );
}

/// The ambiguous references of an export as `(ambiguity, candidate count)`.
fn ambiguities_of(value: &Value) -> Vec<(Value, usize)> {
    value["references"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["outcome"] == "ambiguous")
        .map(|r| {
            (
                r["ambiguity"].clone(),
                r["candidates"].as_array().unwrap().len(),
            )
        })
        .collect()
}

#[test]
fn a_union_exports_ambiguity_union() {
    let dir = tempfile::tempdir().unwrap();
    let source = "class A:\n    def __init__(self):\n        self.items = []\n\n\nclass B:\n    def __init__(self):\n        self.items = ()\n\n\ndef use(e: A | B):\n    return e.items\n";
    let db = index(dir.path(), "union", &[("m.py", source)], &[]);
    let value = export_value(&db);
    assert_eq!(ambiguities_of(&value), [(Value::from("union"), 2)]);
    // Every other reference exports the field with the value null.
    for r in value["references"].as_array().unwrap() {
        assert!(r.get("ambiguity").is_some(), "no ambiguity field: {r}");
        if r["outcome"] != "ambiguous" {
            assert!(r["ambiguity"].is_null(), "{r}");
        }
    }
}

#[test]
fn competing_imports_export_ambiguity_competing() {
    let dir = tempfile::tempdir().unwrap();
    let db = index(
        dir.path(),
        "competing",
        &[
            ("a.py", "def f():\n    return 1\n"),
            ("b.py", "def f():\n    return 2\n"),
            (
                "ambiguous.py",
                "import sys\nif sys.argv:\n    from a import f\nelse:\n    from b import f\nvalue = f()\n",
            ),
        ],
        &[],
    );
    let value = export_value(&db);
    assert_eq!(ambiguities_of(&value), [(Value::from("competing"), 2)]);
}

/// The `unordered` value of every reference of an export, by outcome.
fn unordered_of(value: &Value) -> Vec<(String, Value)> {
    value["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            assert!(r.get("unordered").is_some(), "no unordered field: {r}");
            (
                r["outcome"].as_str().unwrap().to_owned(),
                r["unordered"].clone(),
            )
        })
        .collect()
}

#[test]
fn unordered_is_false_for_a_competing_reference_and_null_for_every_other_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let db = index(
        dir.path(),
        "competing-unordered",
        &[
            ("a.py", "def f():\n    return 1\n"),
            ("b.py", "def f():\n    return 2\n"),
            (
                "ambiguous.py",
                "import sys\nif sys.argv:\n    from a import f\nelse:\n    from b import f\nvalue = f()\n",
            ),
        ],
        &[],
    );
    let kinds = unordered_of(&export_value(&db));
    assert!(
        kinds
            .iter()
            .any(|(o, u)| o == "ambiguous" && *u == Value::Bool(false)),
        "{kinds:?}"
    );
    for (outcome, unordered) in &kinds {
        if outcome != "ambiguous" {
            assert!(unordered.is_null(), "{outcome}: {unordered}");
        }
    }
}

#[test]
fn unordered_is_true_for_a_reference_that_needs_the_order_of_a_failed_hierarchy() {
    let dir = tempfile::tempdir().unwrap();
    // `Z(X, Y)` has no C3 order: `X` comes before its subclass `Y`.
    let source = "class X:\n    def m(self):\n        return 1\n\n\nclass Y(X):\n    def m(self):\n        return 2\n\n\nclass Z(X, Y):\n    def run(self):\n        return self.m()\n";
    let db = index(dir.path(), "unordered", &[("m.py", source)], &[]);
    let value = export_value(&db);
    let kinds = unordered_of(&value);
    let unordered: Vec<_> = kinds
        .iter()
        .filter(|(_, u)| *u == Value::Bool(true))
        .collect();
    assert_eq!(unordered.len(), 1, "{kinds:?}");
    assert_eq!(unordered[0].0, "ambiguous");
    // The reference is competing: the order is missing, so no candidate wins.
    let reference = value["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["unordered"] == Value::Bool(true))
        .unwrap();
    assert_eq!(reference["ambiguity"], "competing");
}
