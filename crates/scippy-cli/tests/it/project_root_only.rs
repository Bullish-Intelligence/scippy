//! `scippy index --project-root-only`: a vault run that ignores every extra root.

use crate::common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{AnalysisResult, IndexRequest, PreparedWorkspace, RootMode, analyze};
use scippy_loci::LociPack;
use scippy_python::PythonPack;
use serde_json::Value;

/// A vault with one `[[root]]` (`inline`) and one root of a `roots_file` (`listed`).
/// The vault has an ignore file that hides `secret.md`.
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
    let inline = base.join("inline");
    let listed = base.join("listed");
    write(
        &vault,
        ".loci/vault.toml",
        &format!(
            "schema = 1\nid = \"root-only\"\nroots_file = \"roots.toml\"\n\n\
             [policy]\nignore_file = \"ignore.txt\"\n\n\
             [[root]]\nname = \"inline\"\npath = \"{}\"\nlister = \"walk\"\nstem_visible = true\n",
            inline.display()
        ),
    );
    write(
        &vault,
        "roots.toml",
        &format!(
            "[[root]]\nname = \"listed\"\npath = \"{}\"\nlister = \"walk\"\n",
            listed.display()
        ),
    );
    write(&vault, "ignore.txt", "secret.md\n");
    write(
        &vault,
        "Home.md",
        "# Home\n\n[[Local]]\n[[inline/Guide]]\n[[listed/Plan]]\n[[Guide]]\n[[secret]]\n",
    );
    write(&vault, "Local.md", "# Local\n\nBack to [[Home]].\n");
    write(&vault, "secret.md", "# Secret\n");
    write(&vault, "tool.py", "def helper():\n    return 1\n");
    write(&inline, "Guide.md", "# Guide\n\n[[Plan]]\n");
    write(&inline, "mod.py", "def inline_func():\n    return 2\n");
    write(&listed, "Plan.md", "# Plan\n");
    write(
        &listed,
        "pyproject.toml",
        "[project]\nname = \"listed-pkg\"\nversion = \"1\"\n",
    );
    write(&listed, "lib.py", "def listed_func():\n    return 3\n");
    Workspace {
        _scratch: scratch,
        vault,
        base,
    }
}

fn snapshot(vault: &Path, output: &Path, only: bool) -> AnalysisResult {
    let mut request = IndexRequest::new(vault, output);
    request.root_mode = if only {
        RootMode::ProjectOnly
    } else {
        RootMode::All
    };
    PreparedWorkspace::new(&request, &[&PythonPack, &LociPack])
        .and_then(|workspace| analyze(&workspace, None))
        .unwrap()
}

fn paths(snapshot: &AnalysisResult) -> BTreeSet<String> {
    snapshot
        .documents()
        .iter()
        .map(|d| d.path.as_str().to_owned())
        .collect()
}

/// The state of the link edges of `Home.md`, by the text of the link.
fn link_states(snapshot: &AnalysisResult, vault: &Path) -> Vec<(String, String)> {
    let text = fs::read_to_string(vault.join("Home.md")).unwrap();
    let mut states: Vec<(u32, String, String)> = snapshot
        .edges()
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
        .find(|(text, _)| text == link)
        .unwrap_or_else(|| panic!("no edge for {link}: {states:?}"))
        .1
        .clone()
}

#[test]
fn without_the_flag_the_extra_roots_are_indexed_as_before() {
    let ws = workspace();
    let all = snapshot(&ws.vault, &ws.base.join("all.scip"), false);
    let found = paths(&all);
    for path in [
        "Home.md",
        "Local.md",
        "inline/Guide.md",
        "inline/mod.py",
        "listed/Plan.md",
        "listed/lib.py",
    ] {
        assert!(found.contains(path), "{path} in {found:?}");
    }
    assert!(!found.contains("secret.md"));
    assert_eq!(all.shards(), ["inline", "listed"]);
    assert_eq!(all.root_mode(), RootMode::All);
    let states = link_states(&all, &ws.vault);
    assert_eq!(state_of(&states, "[[inline/Guide]]"), "resolved");
    assert_eq!(state_of(&states, "[[listed/Plan]]"), "resolved");
    assert_eq!(state_of(&states, "[[Guide]]"), "resolved");
    assert!(
        all.support_inputs()
            .iter()
            .any(|i| i.path.ends_with("roots.toml"))
    );
}

#[test]
fn the_flag_drops_every_extra_root_and_keeps_the_vault_rules() {
    let ws = workspace();
    let only = snapshot(&ws.vault, &ws.base.join("only.scip"), true);
    assert_eq!(only.root_mode(), RootMode::ProjectOnly);
    assert!(only.shards().is_empty());
    // Only the files of the project root remain. The ignore file still hides `secret.md`.
    let found = paths(&only);
    assert_eq!(
        found.iter().map(String::as_str).collect::<Vec<_>>(),
        ["Home.md", "Local.md", "tool.py"]
    );
    // The roots file is not an input of the run: the run did not read it.
    assert!(
        !only
            .support_inputs()
            .iter()
            .any(|i| i.path.ends_with("roots.toml")),
        "{:?}",
        only.support_inputs()
    );
    assert!(
        only.support_inputs()
            .iter()
            .any(|i| i.path.ends_with("ignore.txt"))
    );
    // A link inside the project root resolves. A link into an extra root is missing.
    let states = link_states(&only, &ws.vault);
    assert_eq!(state_of(&states, "[[Local]]"), "resolved");
    assert_eq!(state_of(&states, "[[inline/Guide]]"), "missing");
    assert_eq!(state_of(&states, "[[listed/Plan]]"), "missing");
    assert_eq!(state_of(&states, "[[Guide]]"), "missing");
    assert_eq!(state_of(&states, "[[secret]]"), "missing");
    // The flag is in the options, so the input digest differs from a run without it.
    let all = snapshot(&ws.vault, &ws.base.join("all.scip"), false);
    assert_ne!(only.options(), all.options());
}

#[test]
fn the_flag_does_not_read_the_roots_file_or_check_the_roots() {
    let ws = workspace();
    // A missing roots file and a root that does not exist refuse the vault without the flag.
    fs::remove_file(ws.vault.join("roots.toml")).unwrap();
    let only = snapshot(&ws.vault, &ws.base.join("only.scip"), true);
    assert_eq!(paths(&only).len(), 3);
    assert!(
        only.diagnostics()
            .iter()
            .all(|d| !d.code.starts_with("root-") && d.code != "vault-manifest-invalid"),
        "{:?}",
        only.diagnostics()
    );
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

#[test]
fn the_envelope_and_the_revision_record_the_flag_and_a_later_run_needs_no_replacement() {
    let ws = workspace();
    let output = ws.base.join("index.scip");
    let database = ws.base.join("layer.sqlite");

    let only = index(
        &["--project-root-only", "--json"],
        &ws.vault,
        &output,
        &database,
    );
    assert!(
        common::finished(&only),
        "{}",
        String::from_utf8_lossy(&only.stderr)
    );
    let value = &json(&only)["value"];
    assert_eq!(value["project_root_only"], true);
    assert_eq!(value["files"]["indexed"], 3);
    let shown = show(&database);
    assert_eq!(shown["value"]["project_root_only"], true);
    assert_eq!(shown["value"]["strict"], false);

    // The same database takes a run without the flag. The root set key is the project root.
    let all = index(&["--json"], &ws.vault, &output, &database);
    assert!(
        common::finished(&all),
        "{}",
        String::from_utf8_lossy(&all.stderr)
    );
    let value = &json(&all)["value"];
    assert_eq!(value["project_root_only"], false);
    assert_eq!(value["files"]["indexed"], 7);
    assert_eq!(value["metalayer"]["revision"], 2);
    assert_eq!(show(&database)["value"]["project_root_only"], false);

    // And back to the flag again.
    let again = index(
        &["--project-root-only", "--json"],
        &ws.vault,
        &output,
        &database,
    );
    assert!(common::finished(&again));
    assert_eq!(json(&again)["value"]["files"]["indexed"], 3);
    assert_eq!(show(&database)["value"]["project_root_only"], true);
}

#[test]
fn a_run_without_the_flag_reports_it_as_false() {
    let ws = workspace();
    let output = ws.base.join("index.scip");
    let database = ws.base.join("layer.sqlite");
    let run = index(&["--json"], &ws.vault, &output, &database);
    assert_eq!(json(&run)["value"]["project_root_only"], false);
}
