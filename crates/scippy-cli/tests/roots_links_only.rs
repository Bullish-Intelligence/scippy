//! `scippy index --roots-links-only`: the extra roots are link targets, and no file of a root
//! goes through a binding engine.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{AnalysisSnapshot, IndexRequest, ScippyError, index_project_with_snapshot};
use scippy_loci::LociPack;
use scippy_python::PythonPack;
use serde_json::Value;

/// A vault with one `[[root]]` (`code`). A note of the vault links to a Python file of the root.
struct Workspace {
    _scratch: tempfile::TempDir,
    vault: PathBuf,
    base: PathBuf,
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn workspace() -> Workspace {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let code = base.join("code");
    write(
        &vault,
        ".loci/vault.toml",
        &format!(
            "schema = 1\nid = \"links-only\"\n\n\
             [[root]]\nname = \"code\"\npath = \"{}\"\nlister = \"walk\"\n",
            code.display()
        ),
    );
    write(
        &vault,
        "Home.md",
        "# Home\n\n[[Local]]\n[[code/lib.py]]\n[lib](code/pkg/util.py)\n[[code/Guide]]\n\
         [[code/missing.py]]\n",
    );
    write(&vault, "Local.md", "# Local\n\nBack to [[Home]].\n");
    write(&vault, "tool.py", "def helper():\n    return 1\n");
    write(&code, "lib.py", "def lib_func():\n    return 2\n");
    write(&code, "pkg/util.py", "def util_func():\n    return 3\n");
    write(&code, "other.py", "def other_func():\n    return 4\n");
    write(&code, "Guide.md", "# Guide\n\nSee [[lib.py]].\n");
    write(
        &code,
        "pyproject.toml",
        "[project]\nname = \"code-pkg\"\nversion = \"1\"\n",
    );
    Workspace {
        _scratch: scratch,
        vault,
        base,
    }
}

fn snapshot(vault: &Path, output: &Path, links_only: bool) -> AnalysisSnapshot {
    let mut request = IndexRequest::new(vault, output);
    request.roots_links_only = links_only;
    index_project_with_snapshot(&request, &[&PythonPack, &LociPack])
        .unwrap()
        .1
}

fn paths(snapshot: &AnalysisSnapshot) -> BTreeSet<String> {
    snapshot.documents.iter().map(|d| d.path.clone()).collect()
}

/// The state of the link edges of `Home.md`, by the text of the link.
fn link_states(snapshot: &AnalysisSnapshot, vault: &Path) -> Vec<(String, String)> {
    let text = fs::read_to_string(vault.join("Home.md")).unwrap();
    let mut states: Vec<(u32, String, String)> = snapshot
        .edges
        .iter()
        .filter(|e| e.path == "Home.md" && e.kind == "link")
        .map(|e| {
            let (start, end) = e.span;
            (
                start,
                text[start as usize..end as usize].to_string(),
                e.state.clone().unwrap_or_default(),
            )
        })
        .collect();
    states.sort();
    states.into_iter().map(|(_, t, s)| (t, s)).collect()
}

fn state_of(states: &[(String, String)], link: &str) -> String {
    states
        .iter()
        .find(|(text, _)| text.contains(link))
        .unwrap_or_else(|| panic!("no edge for {link}: {states:?}"))
        .1
        .clone()
}

#[test]
fn the_links_into_a_root_resolve_and_no_python_document_of_the_root_exists() {
    let ws = workspace();
    let all = snapshot(&ws.vault, &ws.base.join("all.scip"), false);
    let links = snapshot(&ws.vault, &ws.base.join("links.scip"), true);

    // The flags: the mode is on, and the other mode is off.
    assert!(links.roots_links_only);
    assert!(!links.project_root_only);
    assert!(!all.roots_links_only);
    assert_ne!(links.options, all.options);
    // The run keeps the root names: each root file has the root of a full run.
    assert_eq!(links.shards, ["code"]);
    assert_eq!(all.shards, ["code"]);

    // Every link has the state of the full run.
    let full = link_states(&all, &ws.vault);
    let only = link_states(&links, &ws.vault);
    assert_eq!(full, only);
    assert_eq!(state_of(&only, "[[code/lib.py]]"), "resolved");
    assert_eq!(state_of(&only, "code/pkg/util.py"), "resolved");
    assert_eq!(state_of(&only, "[[code/Guide]]"), "resolved");
    assert_eq!(state_of(&only, "[[code/missing.py]]"), "missing");

    // The Python files of the root have no document with a language. A linked file is a stub.
    let found = paths(&links);
    assert!(!found.contains("code/other.py"), "{found:?}");
    for path in ["code/lib.py", "code/pkg/util.py"] {
        let doc = links
            .documents
            .iter()
            .find(|d| d.path == path)
            .unwrap_or_else(|| panic!("no stub for {path}: {found:?}"));
        assert!(doc.language.is_empty(), "{path} is a stub");
        assert!(doc.pack.is_none());
        assert!(doc.sha256.is_none());
        assert!(doc.sites.is_empty());
        assert!(
            doc.symbols
                .iter()
                .all(|s| !s.symbol.contains("lib_func") && !s.symbol.contains("util_func"))
        );
    }
    // A note of the root is a note, as in a full run.
    assert!(found.contains("code/Guide.md"));
    // The files of the project root are indexed as before.
    for path in ["Home.md", "Local.md", "tool.py"] {
        assert!(found.contains(path), "{path} in {found:?}");
    }
    // The full run has the Python documents.
    let full_paths = paths(&all);
    assert!(full_paths.contains("code/other.py"));
    assert!(
        all.documents
            .iter()
            .any(|d| d.path == "code/lib.py" && !d.language.is_empty() && d.pack.is_some())
    );
}

#[test]
fn the_mode_loses_no_input_on_its_own() {
    let ws = workspace();
    // A root file that no engine could read does not matter in this mode.
    write(&ws.base.join("code"), "broken.py", "def (:\n");
    let all = snapshot(&ws.vault, &ws.base.join("all.scip"), false);
    let links = snapshot(&ws.vault, &ws.base.join("links.scip"), true);
    assert!(
        all.lost_files.iter().any(|f| f.path == "code/broken.py"),
        "{:?}",
        all.lost_files
    );
    assert!(links.lost_files.is_empty(), "{:?}", links.lost_files);
    assert!(links.input_complete);
    assert!(links.analysis_exact);
}

#[test]
fn the_two_root_options_exclude_each_other() {
    let ws = workspace();
    let mut request = IndexRequest::new(&ws.vault, ws.base.join("x.scip"));
    request.roots_links_only = true;
    request.project_root_only = true;
    let result = index_project_with_snapshot(&request, &[&PythonPack, &LociPack]);
    assert!(matches!(result, Err(ScippyError::InvalidRequest(_))));
}

fn index(args: &[&str], vault: &Path, output: &Path, database: &Path) -> std::process::Output {
    common::scippy()
        .arg("index")
        .arg(vault)
        .arg("-o")
        .arg(output)
        .arg("--metalayer")
        .arg(database)
        .arg("--no-identity")
        .args(args)
        .output()
        .unwrap()
}

fn json(output: &std::process::Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn show(database: &Path) -> Value {
    let output = common::scippy()
        .args(["metalayer", "show", "--db"])
        .arg(database)
        .arg("--json")
        .output()
        .unwrap();
    json(&output)
}

/// The input digest of the latest revision, from the text form of `metalayer show`.
fn input_digest(database: &Path) -> String {
    let output = common::scippy()
        .args(["metalayer", "show", "--db"])
        .arg(database)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("input_digest"))
        .map(|d| d.trim().to_string())
        .expect("an input_digest line")
}

#[test]
fn the_envelope_and_the_revision_record_the_flag() {
    let ws = workspace();
    let output = ws.base.join("index.scip");
    let database = ws.base.join("layer.sqlite");

    let run = index(
        &["--roots-links-only", "--json"],
        &ws.vault,
        &output,
        &database,
    );
    assert!(
        common::finished(&run),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let envelope = json(&run);
    assert_eq!(envelope["input_complete"], true);
    let value = &envelope["value"];
    assert_eq!(value["roots_links_only"], true);
    assert_eq!(value["project_root_only"], false);
    let digest_one = input_digest(&database);
    let shown = show(&database);
    assert_eq!(shown["value"]["roots_links_only"], true);
    assert_eq!(shown["value"]["project_root_only"], false);

    // A run without the flag follows on the same database, with another input digest.
    let all = index(&["--json"], &ws.vault, &output, &database);
    assert!(common::finished(&all));
    let value = &json(&all)["value"];
    assert_eq!(value["roots_links_only"], false);
    assert_ne!(input_digest(&database), digest_one);
    assert_eq!(show(&database)["value"]["roots_links_only"], false);
}

#[test]
fn the_cli_refuses_both_root_options() {
    let ws = workspace();
    let run = index(
        &["--roots-links-only", "--project-root-only"],
        &ws.vault,
        &ws.base.join("index.scip"),
        &ws.base.join("layer.sqlite"),
    );
    assert_eq!(run.status.code(), Some(2));
    assert!(!ws.base.join("index.scip").exists());
}

#[test]
fn a_run_without_the_flag_reports_it_as_false() {
    let ws = workspace();
    let run = index(
        &["--json"],
        &ws.vault,
        &ws.base.join("index.scip"),
        &ws.base.join("layer.sqlite"),
    );
    assert_eq!(json(&run)["value"]["roots_links_only"], false);
}

/// The files of the export, by path: the root, the real path, and the status.
fn exported_files(database: &Path) -> BTreeMap<String, (String, Value, String)> {
    let output = common::scippy()
        .args(["metalayer", "export", "--db"])
        .arg(database)
        .arg("--json")
        .output()
        .unwrap();
    json(&output)["value"]["files"]
        .as_array()
        .expect("a list of files")
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_string(),
                (
                    f["root"].as_str().unwrap().to_string(),
                    f["real_path"].clone(),
                    f["status"].as_str().unwrap().to_string(),
                ),
            )
        })
        .collect()
}

/// The names in the `root_member` table of the database.
fn root_members(database: &Path) -> Vec<String> {
    let connection = rusqlite::Connection::open(database).unwrap();
    let mut statement = connection
        .prepare("SELECT path FROM root_member ORDER BY path")
        .unwrap();
    statement
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_root_file_has_the_root_and_the_real_path_of_a_full_run() {
    let ws = workspace();
    let full_db = ws.base.join("full.sqlite");
    let links_db = ws.base.join("links.sqlite");
    let full = index(&[], &ws.vault, &ws.base.join("full.scip"), &full_db);
    assert!(common::finished(&full));
    let links = index(
        &["--roots-links-only"],
        &ws.vault,
        &ws.base.join("links.scip"),
        &links_db,
    );
    assert!(common::finished(&links));
    let full_files = exported_files(&full_db);
    let links_files = exported_files(&links_db);

    // The root names are the same, so a consumer can tell a root file from a vault file.
    assert_eq!(root_members(&links_db), ["", "code"]);
    assert_eq!(root_members(&links_db), root_members(&full_db));

    // The root notes and the link-target stubs are in the links-only export.
    for path in ["code/Guide.md", "code/lib.py", "code/pkg/util.py"] {
        assert!(links_files.contains_key(path), "{path} in {links_files:?}");
    }
    // Each file of both exports has the same root, real path, and status.
    for (path, in_links) in &links_files {
        let in_full = full_files
            .get(path)
            .unwrap_or_else(|| panic!("{path} only in the links-only export"));
        assert_eq!(in_full, in_links, "{path}");
    }
    assert_eq!(links_files["code/lib.py"].0, "code");
    assert!(links_files["code/lib.py"].1.is_string());
    assert_eq!(links_files["Home.md"].0, "");
    assert!(links_files["Home.md"].1.is_null());

    // A selection of the vault files only (root "") gives the same set in both modes.
    let own = |files: &BTreeMap<String, (String, Value, String)>| -> BTreeSet<String> {
        files
            .iter()
            .filter(|(_, (root, _, _))| root.is_empty())
            .map(|(path, _)| path.clone())
            .collect()
    };
    assert_eq!(own(&links_files), own(&full_files));
    assert_eq!(
        own(&links_files),
        ["Home.md", "Local.md", "tool.py"]
            .into_iter()
            .map(String::from)
            .collect()
    );
}
