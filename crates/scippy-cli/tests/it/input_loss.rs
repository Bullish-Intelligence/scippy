//! A failed root is lost input (defect R03, difference D3), and the facts database holds the
//! losses (difference D9).
//!
//! Main at 6c1ad31b reported a root that does not exist as `warning[root-unavailable]` only. The
//! run said `input_complete: true`, and a strict run published a revision that had lost every
//! fact of the root. Now each root that a pack cannot list is a loss at the root name.

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use scippy_core::{
    AnalysisResult, IndexRequest, InputLoss, LossReason, LossScope, PreparedWorkspace, RootMode,
    analyze,
};
use scippy_loci::LociPack;
use scippy_metalayer::Metalayer;
use scippy_python::PythonPack;
use serde_json::Value;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A vault with the note `notes/n.md` and the roots `roots`, a list of `[[root]]` tables.
struct Vault {
    _dir: tempfile::TempDir,
    root: PathBuf,
    base: PathBuf,
}

fn vault(roots: &str) -> Vault {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("vault");
    write(
        &root,
        ".loci/vault.toml",
        &format!("schema = 1\nid = \"x\"\n{roots}"),
    );
    write(&root, "notes/n.md", "# N\n");
    Vault {
        _dir: dir,
        root,
        base,
    }
}

fn root_table(name: &str, path: &Path, lister: &str) -> String {
    format!(
        "[[root]]\nname = \"{name}\"\npath = \"{}\"\nlister = \"{lister}\"\n",
        path.display()
    )
}

fn snapshot(v: &Vault, mode: RootMode) -> AnalysisResult {
    let mut request = IndexRequest::new(&v.root, v.base.join("index.scip"));
    request.root_mode = mode;
    PreparedWorkspace::new(&request, &[&PythonPack, &LociPack])
        .and_then(|workspace| analyze(&workspace, None))
        .unwrap()
}

/// The losses as (path, reason).
fn losses(s: &AnalysisResult) -> Vec<(Option<&str>, &str)> {
    s.lost_input()
        .iter()
        .map(|l| (l.path(), l.reason.code()))
        .collect()
}

#[test]
fn a_missing_root_is_a_loss_at_the_root_name() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().canonicalize().unwrap().join("no-such-folder");
    let v = vault(&root_table("gone", &gone, "walk"));
    let s = snapshot(&v, RootMode::All);
    assert!(!s.input_complete());
    assert_eq!(losses(&s), [(Some("gone"), "root-unavailable")]);
    // The warning stays, with its code.
    assert!(s.diagnostics().iter().any(|d| d.code == "root-unavailable"));
}

#[test]
fn a_root_that_cannot_be_listed_is_a_loss_at_the_root_name() {
    // A `git` root that is no repository: `git ls-files` fails. This needs no file permission.
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().canonicalize().unwrap().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let v = vault(&root_table("plain", &plain, "git"));
    let s = snapshot(&v, RootMode::All);
    assert!(!s.input_complete());
    assert_eq!(losses(&s), [(Some("plain"), "root-list-failed")]);
    assert!(s.diagnostics().iter().any(|d| d.code == "root-list-failed"));
}

#[test]
fn a_valid_empty_root_is_not_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().canonicalize().unwrap().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let v = vault(&root_table("empty", &empty, "walk"));
    let s = snapshot(&v, RootMode::All);
    assert!(s.input_complete());
    assert!(s.lost_input().is_empty(), "{:?}", s.lost_input());
}

#[test]
fn project_only_reports_no_loss_for_extra_roots() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().canonicalize().unwrap().join("no-such-folder");
    let v = vault(&root_table("gone", &gone, "walk"));
    let s = snapshot(&v, RootMode::ProjectOnly);
    assert!(s.input_complete());
    assert!(s.lost_input().is_empty(), "{:?}", s.lost_input());
}

#[test]
fn links_only_keeps_the_link_targets_and_their_losses() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let code = base.join("code");
    write(&code, "lib.py", "def f():\n    return 1\n");
    let gone = base.join("no-such-folder");
    let both = format!(
        "{}{}",
        root_table("code", &code, "walk"),
        root_table("gone", &gone, "walk")
    );
    let v = vault(&both);
    write(&v.root, "notes/n.md", "# N\n\n[[code/lib.py]]\n");
    // The listing still names the root, so a lost root is lost, and the good root is a link target.
    let s = snapshot(&v, RootMode::LinksOnly);
    assert_eq!(losses(&s), [(Some("gone"), "root-unavailable")]);
    // A root file is a stub document, a link target. No pack parses it.
    let stub = s.documents().iter().find(|d| d.path == "code/lib.py");
    assert!(
        stub.is_some_and(|d| d.language.is_empty()),
        "{:?}",
        s.documents().iter().map(|d| &d.path).collect::<Vec<_>>()
    );
    let target = s
        .edges()
        .iter()
        .find(|e| e.path == "notes/n.md" && e.kind == "link")
        .expect("the link edge");
    assert_eq!(target.state.as_deref(), Some("resolved"), "{target:?}");
}

#[test]
fn a_loss_is_a_record_of_its_scope() {
    let loss = InputLoss::at_text("gone", LossReason::RootUnavailable);
    assert!(matches!(loss.scope, LossScope::Path(_)));
}

fn index(v: &Vault, extra: &[&str], output: &Path, database: &Path) -> Output {
    common::scippy()
        .arg("index")
        .arg(&v.root)
        .args(extra)
        .arg("-o")
        .arg(output)
        .arg("--metalayer")
        .arg(database)
        .arg("--json")
        .output()
        .unwrap()
}

fn revision(database: &Path) -> (i64, bool) {
    let mut layer = Metalayer::open_read_only(database).unwrap();
    let view = layer.view().unwrap().unwrap();
    (view.revision().id, view.revision().input_complete)
}

#[test]
fn a_strict_run_after_a_publication_keeps_the_previous_revision_and_scip_file() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let code = base.join("code");
    write(&code, "lib.py", "def f():\n    return 1\n");
    let v = vault(&root_table("code", &code, "walk"));
    let output = v.base.join("index.scip");
    let database = v.base.join("layer.sqlite");
    let first = index(&v, &["--strict"], &output, &database);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let scip = fs::read(&output).unwrap();
    assert_eq!(revision(&database), (1, true));

    // The root disappears. The strict run refuses and keeps both outputs.
    fs::remove_dir_all(&code).unwrap();
    let second = index(&v, &["--strict"], &output, &database);
    assert_eq!(second.status.code(), Some(1), "{second:?}");
    assert_eq!(fs::read(&output).unwrap(), scip);
    assert_eq!(revision(&database), (1, true));

    // A run that is not strict finishes with exit 3 and records the loss.
    let third = index(&v, &[], &output, &database);
    assert_eq!(third.status.code(), Some(3), "{third:?}");
    let value: Value = serde_json::from_slice(&third.stdout).unwrap();
    assert_eq!(value["input_complete"], false, "{value}");
    assert_eq!(revision(&database), (2, false));
    let mut layer = Metalayer::open_read_only(&database).unwrap();
    let stored = layer.view().unwrap().unwrap().lost_input().unwrap();
    assert_eq!(
        stored,
        [InputLoss::at_text("code", LossReason::RootUnavailable)]
    );
}

#[test]
fn scoped_strictness_refuses_a_root_loss_inside_its_selection_only() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().canonicalize().unwrap().join("no-such-folder");
    let v = vault(&root_table("gone", &gone, "walk"));
    let run = |scope: &str, name: &str| {
        let output = v.base.join(format!("{name}.scip"));
        let database = v.base.join(format!("{name}.sqlite"));
        index(&v, &["--strict-scope", scope], &output, &database)
    };
    // The selection is the root: refused.
    assert_eq!(run("gone", "a").status.code(), Some(1));
    // The selection lies inside the lost root: refused.
    assert_eq!(run("gone/src/deep", "b").status.code(), Some(1));
    // The selection lies outside the lost root: accepted. The run still reports the loss.
    let outside = run("notes", "c");
    assert_eq!(outside.status.code(), Some(3), "{outside:?}");
    let value: Value = serde_json::from_slice(&outside.stdout).unwrap();
    assert_eq!(value["value"]["strict_scope"]["complete"], true, "{value}");
    assert_eq!(value["input_complete"], false);
    // A prefix matches whole segments: `gon` is not `gone`.
    assert_eq!(run("gon", "d").status.code(), Some(3));
}

/// The fixture `r03_missing_root` has a root that does not exist. Main at 6c1ad31b: exit 0,
/// `input_complete: true`, and a database without the table `lost_input`. Now: exit 3,
/// `input_complete: false`, and one row in `lost_input` at the root name.
#[test]
fn the_fixture_shows_the_old_complete_run_as_a_run_with_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("fixture");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../languages/loci/tests/fixtures/r03_missing_root");
    common::copy_tree(&fixture, &root);
    let output = dir.path().join("index.scip");
    let database = dir.path().join("layer.sqlite");
    let run = common::scippy()
        .arg("index")
        .arg(&root)
        .arg("-o")
        .arg(&output)
        .arg("--metalayer")
        .arg(&database)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(3), "{run:?}");
    let value: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(value["input_complete"], false);
    let db = rusqlite::Connection::open(&database).unwrap();
    let rows: Vec<(String, Option<String>, String)> = db
        .prepare("SELECT scope, path, reason FROM lost_input")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        [(
            "path".to_string(),
            Some("gone".to_string()),
            "root-unavailable".to_string()
        )]
    );
}

// A root lister that drops input reports it, with the code and the scope of the vault walker.

mod lister {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// Remove all permissions from `path`. False when the process can read it anyway (root).
    fn lock(path: &Path) -> bool {
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        fs::read(path).is_err() && fs::read_dir(path).is_err()
            || fs::read(path).is_err() && path.is_file()
    }

    fn unlock(path: &Path) {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The run of the command line: the limits come from the pack.
    fn cli_snapshot(v: &Vault) -> AnalysisResult {
        let mut request = IndexRequest::new(&v.root, v.base.join("index.scip"));
        request.limit_overrides = Some(scippy_core::LimitOverrides::default());
        PreparedWorkspace::new(&request, &[&PythonPack, &LociPack])
            .and_then(|workspace| analyze(&workspace, None))
            .unwrap()
    }

    /// A walk root `r` over the folder `code`.
    fn walk_vault(code: &Path, extra: &str) -> Vault {
        vault(&format!("{}{extra}", root_table("r", code, "walk")))
    }

    fn pairs(s: &AnalysisResult) -> Vec<(String, String)> {
        s.lost_input()
            .iter()
            .map(|l| {
                (
                    l.path().unwrap_or("<run>").to_string(),
                    l.reason.to_string(),
                )
            })
            .collect()
    }

    /// Each loss has a warning or an error diagnostic of the same code.
    fn assert_each_loss_is_reported(s: &AnalysisResult) {
        for loss in s.lost_input() {
            assert!(
                s.diagnostics().iter().any(|d| d.code == loss.reason.code()),
                "no diagnostic for {loss:?}: {:?}",
                s.diagnostics()
            );
        }
    }

    #[test]
    fn an_unreadable_folder_is_a_loss_at_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "ok.md", "# Ok\n");
        write(&code, "sub/deep/a.md", "# A\n");
        let locked = code.join("sub");
        if !lock(&locked) {
            unlock(&locked);
            return;
        }
        let s = snapshot(&walk_vault(&code, ""), RootMode::All);
        unlock(&locked);
        assert!(!s.input_complete());
        assert_eq!(
            pairs(&s),
            [("r/sub".to_string(), "unreadable-directory".to_string())]
        );
        assert_each_loss_is_reported(&s);
    }

    #[test]
    fn an_unreadable_root_folder_is_a_loss_at_the_root_name() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "a.md", "# A\n");
        if !lock(&code) {
            unlock(&code);
            return;
        }
        let s = snapshot(&walk_vault(&code, ""), RootMode::All);
        unlock(&code);
        assert!(!s.input_complete());
        assert_eq!(
            pairs(&s),
            [("r".to_string(), "unreadable-directory".to_string())]
        );
    }

    #[test]
    fn a_name_that_is_not_utf8_is_a_loss_at_the_parent_folder() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "ok.md", "# Ok\n");
        fs::create_dir_all(code.join("sub")).unwrap();
        fs::write(code.join(OsStr::from_bytes(b"top\xff.md")), "# T\n").unwrap();
        fs::write(
            code.join("sub").join(OsStr::from_bytes(b"bad\xff.md")),
            "# B\n",
        )
        .unwrap();
        // A file that is not a note and that no claim names is not input of the vault.
        fs::write(code.join(OsStr::from_bytes(b"pic\xff.png")), "x").unwrap();
        let s = snapshot(&walk_vault(&code, ""), RootMode::All);
        assert!(!s.input_complete());
        assert_eq!(
            pairs(&s),
            [
                ("r".to_string(), "non-utf8-path".to_string()),
                ("r/sub".to_string(), "non-utf8-path".to_string()),
            ]
        );
        assert_each_loss_is_reported(&s);
    }

    #[test]
    fn a_folder_name_that_is_not_utf8_is_a_loss_at_the_parent_folder() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "ok.md", "# Ok\n");
        fs::create_dir_all(code.join(OsStr::from_bytes(b"d\xff"))).unwrap();
        let s = snapshot(&walk_vault(&code, ""), RootMode::All);
        assert_eq!(pairs(&s), [("r".to_string(), "non-utf8-path".to_string())]);
    }

    #[test]
    fn a_backslash_name_is_a_loss_at_the_parent_folder() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "ok.md", "# Ok\n");
        write(&code, "sub/back\\slash.md", "# B\n");
        write(&code, "top\\slash.md", "# T\n");
        // A name that is not a note and that no claim names is not input of the vault.
        write(&code, "sub/odd\\name.png", "x");
        let s = snapshot(&walk_vault(&code, ""), RootMode::All);
        assert!(!s.input_complete());
        assert_eq!(
            pairs(&s),
            [
                ("r".to_string(), "invalid-path".to_string()),
                ("r/sub".to_string(), "invalid-path".to_string()),
            ]
        );
        assert_each_loss_is_reported(&s);
    }

    /// The paths of the documents of a run.
    fn documents(s: &AnalysisResult) -> Vec<&str> {
        let mut paths: Vec<&str> = s.documents().iter().map(|d| d.path.as_str()).collect();
        paths.sort_unstable();
        paths
    }

    #[test]
    fn a_newline_name_is_a_note_in_a_root_as_in_the_vault() {
        // The vault walker and the `VaultPath` of loci-core accept a newline in a name. The
        // lister of a root must agree: the note is input, not a loss.
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "ok.md", "# Ok\n");
        write(&code, "other/new\nline.md", "# N\n");
        for lister in ["walk", "git"] {
            if lister == "git" {
                let git = |args: &[&str]| {
                    let status = std::process::Command::new("git")
                        .arg("-C")
                        .arg(&code)
                        .args(args)
                        .status()
                        .unwrap();
                    assert!(status.success());
                };
                git(&["init", "-q"]);
                git(&["add", "-A"]);
            }
            let v = vault(&root_table("r", &code, lister));
            // The same name in the vault walker.
            write(&v.root, "notes/new\nline.md", "# V\n");
            let s = snapshot(&v, RootMode::All);
            assert!(s.input_complete(), "{lister}: {:?}", s.lost_input());
            assert!(s.lost_input().is_empty(), "{lister}: {:?}", s.lost_input());
            let paths = documents(&s);
            assert!(paths.contains(&"notes/new\nline.md"), "{lister}: {paths:?}");
            assert!(
                paths.contains(&"r/other/new\nline.md"),
                "{lister}: {paths:?}"
            );
        }
    }

    #[test]
    fn an_unreadable_note_is_a_loss_at_the_file_when_the_lister_sniffs() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "ok.md", "# Ok\n");
        write(&code, "locked.md", "# L\n");
        let locked = code.join("locked.md");
        if !lock(&locked) {
            unlock(&locked);
            return;
        }
        // The default sniffs. A lister that does not sniff leaves the read to the core, which
        // reports the same loss.
        let sniff = snapshot(&walk_vault(&code, ""), RootMode::All);
        let no_sniff = snapshot(&walk_vault(&code, "binary_sniff = false\n"), RootMode::All);
        unlock(&locked);
        let expected = [("r/locked.md".to_string(), "unreadable-file".to_string())];
        assert_eq!(pairs(&sniff), expected);
        assert_eq!(pairs(&no_sniff), expected);
        assert_each_loss_is_reported(&sniff);
    }

    #[test]
    fn a_note_over_every_cap_is_a_loss_at_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().canonicalize().unwrap().join("code");
        write(&code, "small.md", "# S\n");
        write(&code, "big.md", &"x".repeat(3000));
        // The cap of the root is under the size of the note, and the vault cap is higher.
        let both = |cap: u64| walk_vault(&code, &format!("note_max_bytes = {cap}\n"));
        // The note is over the cap of the root and over the cap of the vault walker.
        let over_all = snapshot(&both(2000), RootMode::All);
        assert_eq!(
            pairs(&over_all),
            [("r/big.md".to_string(), "file-too-large".to_string())]
        );
        assert_each_loss_is_reported(&over_all);
        // The note is over the cap of the root only: the walker cap is the default 1 MiB here.
        write(&code, "mid.md", &"y".repeat(1500));
        let over_root = snapshot(&both(1000), RootMode::All);
        assert_eq!(
            pairs(&over_root),
            [
                ("r/big.md".to_string(), "file-too-large".to_string()),
                ("r/mid.md".to_string(), "file-too-large".to_string()),
            ]
        );
    }

    #[test]
    fn a_file_in_a_root_and_in_the_vault_has_the_same_loss() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        // The same files, once as the folder `notes` of a vault and once as a root `r`.
        let lay_out = |folder: &Path| {
            write(folder, "ok.md", "# Ok\n");
            write(folder, "sub/back\\slash.md", "# B\n");
            fs::write(
                folder.join("sub").join(OsStr::from_bytes(b"bad\xff.md")),
                "# B\n",
            )
            .unwrap();
            write(folder, "big/big.md", &"x".repeat(3000));
        };
        let code = base.join("code");
        lay_out(&code);
        let in_root = snapshot(&walk_vault(&code, "note_max_bytes = 2000\n"), RootMode::All);
        let v = vault("[policy]\nnote_max_bytes = 2000\n");
        lay_out(&v.root.join("notes"));
        let in_vault = cli_snapshot(&v);
        let vault_pairs: Vec<(String, String)> = pairs(&in_vault)
            .into_iter()
            .map(|(p, r)| (p.replacen("notes", "r", 1), r))
            .collect();
        let mut vault_pairs = vault_pairs;
        vault_pairs.sort();
        let mut root_pairs = pairs(&in_root);
        root_pairs.sort();
        assert_eq!(root_pairs, vault_pairs);
        assert_eq!(root_pairs.len(), 3, "{root_pairs:?}");
    }
}

/// A refusal writes no output file. The trace file is output. The graph cache is a cache: a
/// refused run can fill it.
#[test]
fn a_refused_run_writes_no_trace_file_and_a_passing_run_writes_it() {
    use scippy_metalayer::{Strictness, index_and_publish};
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let gone = base.join("no-such-folder");
    let v = vault(&root_table("gone", &gone, "walk"));
    write(
        &v.root,
        "m.py",
        "def f():\n    return 1\n\n\ndef g():\n    return f()\n",
    );
    let trace = base.join("trace.tsv");
    fs::write(&trace, "old trace\n").unwrap();
    let cache = base.join("graph-cache.sqlite");
    let mut request = IndexRequest::new(&v.root, v.base.join("index.scip"));
    request.trace = Some(trace.clone());
    request.graph_cache = Some(cache.clone());
    let packs: [&dyn scippy_core::LanguagePack; 2] = [&PythonPack, &LociPack];

    // The strict run refuses: the root is lost. The old trace stays, and so does the absence of
    // the SCIP file.
    let refused = index_and_publish(&request, &packs, &Strictness::Run, None);
    assert!(refused.is_err());
    assert_eq!(fs::read_to_string(&trace).unwrap(), "old trace\n");
    assert!(!request.output.exists());

    // The same run with no trace file of its own does not create one.
    fs::remove_file(&trace).unwrap();
    assert!(index_and_publish(&request, &packs, &Strictness::Run, None).is_err());
    assert!(!trace.exists());

    // The graph cache is not output. The refused runs filled it.
    assert!(cache.exists());

    // A run that passes writes the trace.
    let passed = index_and_publish(&request, &packs, &Strictness::Off, None);
    assert!(passed.is_ok());
    assert!(!fs::read_to_string(&trace).unwrap().is_empty());
    assert!(request.output.exists());
}
