//! Check the sites and the references of `metalayer export`.

use crate::common;

use std::fs;
use std::path::Path;
use std::process::Output;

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

#[test]
fn the_export_leaves_out_local_sites_and_moves_their_content_to_the_next_container() {
    let dir = tempfile::tempdir().unwrap();
    let source = "def f():\n    x = 1\n    return x\n\nclass A:\n    y = 2\n";
    let db = index(dir.path(), "locals", &[("m.py", source)], &[]);
    let value = export_value(&db);
    let sites: Vec<_> = sites_of(&value, "m.py")
        .into_iter()
        .map(|s| {
            (
                s["id"].as_u64().unwrap(),
                s["name"].as_str().unwrap(),
                s["container"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        sites,
        [
            (1, "m", None),
            (2, "f", Some(1)),
            (3, "A", Some(1)),
            (4, "y", Some(3))
        ]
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
