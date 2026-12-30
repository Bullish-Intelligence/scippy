//! Notes and code in one project: the links of the notes in the SCIP index, and the effect of
//! the notes on the run.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Output;

use protobuf::Message;
use scip::types::{Index, SymbolRole};

fn write(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn index(root: &Path, output: &Path, args: &[&str]) -> Output {
    crate::common::scippy()
        .arg("index")
        .arg(root)
        .arg("-o")
        .arg(output)
        .args(args)
        .output()
        .unwrap()
}

/// The links of `notes/Links.md` in the index, by line from 0: the symbol and the roles.
fn links(text: &str) -> BTreeMap<i32, (String, i32)> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(
        &root,
        "pkg/app.py",
        "import os\n\ndef run(x):\n    return x\n",
    );
    write(&root, "README.md", "# Read me\n");
    write(
        &root,
        "notes/Home.md",
        "# Home\n## A\n### Setup\n## B\n### Setup\n## Setup\n",
    );
    write(&root, "notes/Links.md", text);
    let output = dir.path().join("index.scip");
    let run = index(&root, &output, &[]);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    let index = Index::parse_from_bytes(&fs::read(&output).unwrap()).unwrap();
    let defined: Vec<&str> = index
        .documents
        .iter()
        .flat_map(|d| d.symbols.iter().map(|s| s.symbol.as_str()))
        .collect();
    let document = index
        .documents
        .iter()
        .find(|d| d.relative_path == "notes/Links.md")
        .unwrap();
    document
        .occurrences
        .iter()
        .filter(|o| o.symbol_roles & SymbolRole::Definition as i32 == 0)
        .map(|o| {
            // A tag has no definition: no document declares it.
            let tag = o.symbol.starts_with("scippy notes workspace . tags/");
            assert!(tag || defined.contains(&o.symbol.as_str()), "{}", o.symbol);
            let line = match o.typed_range.as_ref().unwrap() {
                scip::types::occurrence::Typed_range::SingleLineRange(r) => r.line,
                other => panic!("a link lies on one line: {other:?}"),
            };
            (line, (o.symbol.clone(), o.symbol_roles))
        })
        .collect()
}

#[test]
fn the_index_holds_the_links_from_notes_to_notes_and_code() {
    let found = links(
        "[[Home]]\n![[README]]\n[code](../pkg/app.py#L3)\n[import](../pkg/app.py#L1)\n[none](../pkg/app.py#L99)\n[[Gone]]\n",
    );
    let home = "scippy notes workspace . notes/notes/Home/".to_owned();
    assert_eq!(found[&0], (home, 0));
    let read = SymbolRole::ReadAccess as i32;
    let readme = "scippy notes workspace . notes/README/".to_owned();
    assert_eq!(found[&1], (readme, read));
    // The function, not its parameter on the same line.
    assert_eq!(found[&2].0, "scippy python workspace . pkg/app/run().");
    // A line with no declaration names the file.
    assert_eq!(found[&3].0, "scippy python workspace . pkg/app/");
    assert_eq!(found.len(), 4, "{found:?}");
}

#[test]
fn a_link_that_leaves_the_project_or_lies_in_code_has_no_target() {
    let found = links(
        "[a](../../README.md)\n[b](/etc/README.md)\n[c](gone/README.md)\n```sh\n# Setup\n[d](Home.md)\n```\n\n    [[Home]]\n",
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_link_to_a_repeated_heading_reaches_the_one_that_it_names() {
    let found = links(
        "[1](Home.md#setup)\n[2](Home.md#setup-1)\n[3](Home.md#setup-2)\n[[Home#Setup]]\n[[Home#B#Setup]]\n",
    );
    let names: Vec<&str> = found
        .values()
        .map(|(symbol, _)| symbol.rsplit("Home/").next().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Setup#",
            "`Setup (2)`#",
            "`Setup (3)`#",
            "Setup#",
            "`Setup (2)`#"
        ]
    );
}

/// A note that is not UTF-8 is reported, and only `--strict` fails for it. A lost source file
/// still gives the code 3.
#[test]
fn an_unreadable_note_warns_and_keeps_the_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "a.py", "x = 1\n");
    write(&root, "README.md", b"caf\xe9\n");
    let output = dir.path().join("index.scip");
    let run = index(&root, &output, &["--json"]);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert!(String::from_utf8_lossy(&run.stderr).contains("invalid-utf8"));
    let json: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(json["input_complete"], false);
    assert_eq!(index(&root, &output, &["--strict"]).status.code(), Some(1));
    write(&root, "b.py", b"# caf\xe9\n");
    assert_eq!(index(&root, &output, &[]).status.code(), Some(3));
}

/// A heading that is only a link has the span of the link. The link does not lead to it.
#[test]
fn a_heading_that_is_a_link_keeps_its_target() {
    let found = links("# [[Home]]\n## ../pkg/app.py:3\n## gone.py\n");
    let targets: Vec<&str> = found.values().map(|(symbol, _)| symbol.as_str()).collect();
    assert_eq!(
        targets,
        [
            "scippy notes workspace . notes/notes/Home/",
            "scippy python workspace . pkg/app/run()."
        ]
    );
}

/// A path of a source file in plain text or inline code is a reference when the file exists. A line
/// or a declaration that the file does not hold is a missing link. Any other path is text: it adds
/// nothing.
#[test]
fn a_path_of_a_source_file_in_the_text_links_to_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(
        &root,
        "sub/pkg/app.py",
        "class Box:\n    def run(self, x):\n        return x\n\n\ndef run():\n    return 1\n",
    );
    write(&root, "setup.py", "x = 1\n");
    write(
        &root,
        "sub/docs/Note.md",
        "`pkg/app.py`\nsee pkg/app.py:2.\n`pkg/app.py::Box.run`\n`pkg/app.py::run`\nsetup.py\n\
         pkg/app.py:99\npkg/app.py::gone\nother/app.py\napp.py\n```\npkg/app.py\n```\n",
    );
    let output = dir.path().join("index.scip");
    let trace = dir.path().join("trace");
    let run = index(
        &root,
        &output,
        &["--json", "--trace", trace.to_str().unwrap()],
    );
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    let json: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    // `pkg/app.py:99` and `pkg/app.py::gone`.
    let reasons = serde_json::json!({"missing-target": 2});
    assert_eq!(json["value"]["references"]["unresolved_reasons"], reasons);
    let index = Index::parse_from_bytes(&fs::read(&output).unwrap()).unwrap();
    let note = index
        .documents
        .iter()
        .find(|d| d.relative_path == "sub/docs/Note.md")
        .unwrap();
    let mut found: Vec<&str> = note
        .occurrences
        .iter()
        .filter(|o| o.symbol_roles & SymbolRole::Definition as i32 == 0)
        .map(|o| o.symbol.as_str())
        .collect();
    found.sort_unstable();
    let app = "scippy python workspace . sub/pkg/app/";
    let (method, function) = (format!("{app}Box#run()."), format!("{app}run()."));
    let mut want = vec![
        app,
        &method,
        &method,
        &function,
        "scippy python workspace . setup/",
    ];
    want.sort_unstable();
    assert_eq!(found, want);
    let lines = fs::read_to_string(&trace).unwrap();
    assert!(!lines.contains("note-mention"), "{lines}");
}

/// Projects often link `CLAUDE.md` to `AGENTS.md`. The run says that it skips the link.
#[test]
fn a_note_that_is_a_symbolic_link_keeps_the_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "a.py", "x = 1\n");
    write(&root, "AGENTS.md", "# Agents\n");
    std::os::unix::fs::symlink("AGENTS.md", root.join("CLAUDE.md")).unwrap();
    let output = dir.path().join("index.scip");
    let run = index(&root, &output, &[]);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert!(String::from_utf8_lossy(&run.stderr).contains("symlink-skipped"));
    assert_eq!(index(&root, &output, &["--strict"]).status.code(), Some(1));
    std::os::unix::fs::symlink("a.py", root.join("b.py")).unwrap();
    assert_eq!(index(&root, &output, &[]).status.code(), Some(3));
}

/// The summary counts a link by its result, not as the open question that the pack left.
#[test]
fn the_summary_counts_the_links_by_their_result() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "A.md", "[[B]] [[Gone]] [x](../y.md)\n");
    write(&root, "B.md", "text\n");
    let run = index(&root, &dir.path().join("index.scip"), &["--json"]);
    let json: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    let references = &json["value"]["references"];
    assert_eq!(references["resolved"], 1, "{references}");
    assert_eq!(references["unresolved"], 2);
    let reasons = serde_json::json!({"missing-target": 1, "outside-project": 1});
    assert_eq!(references["unresolved_reasons"], reasons);
}

/// The answer of a `metalayer` command on `database`: the exit code and the value.
fn metalayer(database: &Path, args: &[&str]) -> (Option<i32>, serde_json::Value) {
    let run = crate::common::scippy()
        .arg("metalayer")
        .args(args)
        .arg("--json")
        .arg("--db")
        .arg(database)
        .output()
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_slice(&run.stdout).unwrap_or_else(|e| panic!("{e}: {run:?}"));
    (run.status.code(), json["value"].clone())
}

/// The label, the state and the target file of each link of `notes/Links.md`, in the order of
/// the text.
fn states(database: &Path) -> Vec<(String, String, Option<String>)> {
    let (code, value) = metalayer(database, &["edges", "--from", "notes/Links.md"]);
    assert_eq!(code, Some(0), "{value}");
    let text = |v: &serde_json::Value| v.as_str().map(str::to_owned);
    value["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                text(&item["label"]).unwrap(),
                text(&item["state"]).unwrap(),
                text(&item["target_path"]),
            )
        })
        .collect()
}

/// A link to a file or a folder that no pack indexes is not missing. Nothing outside the project
/// counts, and no symbolic link is followed: the link itself is such a file. `check` looks for
/// these paths again.
#[test]
fn a_link_to_what_no_pack_indexes_is_not_missing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(dir.path(), "outside.png", "x");
    write(dir.path(), "away/in.png", "x");
    for path in [
        "img/a b.png",
        "img/doc.pdf",
        "img/deep/photo.jpg",
        "node_modules/pkg/logo.svg",
        "notes/Gone/.keep",
        "notes/docs/.keep",
        "notes/both.png",
    ] {
        write(&root, path, "x");
    }
    write(&root, "notes/docs.md", "# Docs\n");
    std::os::unix::fs::symlink("../../away", root.join("notes/away")).unwrap();
    std::os::unix::fs::symlink("../img/doc.pdf", root.join("notes/alias.pdf")).unwrap();
    let cases = [
        ("[a](../img/a%20b.png)", "unindexed"),
        ("[b](/img/doc.pdf#page=2)", "unindexed"),
        ("![[photo.jpg]]", "unindexed"),
        ("![[deep/photo.jpg]]", "unindexed"),
        ("[c](../img)", "unindexed"),
        ("[d](docs/)", "unindexed"),
        ("[e](../node_modules/pkg/logo.svg)", "unindexed"),
        ("![[both.png]]", "unindexed"),
        ("![[other/photo.jpg]]", "missing"),
        ("[f](../img/gone.png)", "missing"),
        ("[g](../img/doc.pdf/)", "missing"),
        // A wikilink names a note, also when a folder has the name.
        ("[[Gone]]", "missing"),
        ("[h](../../outside.png)", "missing"),
        ("[i](away/in.png)", "missing"),
        ("[j](alias.pdf)", "unindexed"),
    ];
    let text: String = cases.iter().map(|(link, _)| format!("{link}\n")).collect();
    write(&root, "notes/Links.md", text);
    let database = dir.path().join("layer.sqlite");
    let output = dir.path().join("index.scip");
    let publish = || {
        let args = ["--json", "--metalayer", database.to_str().unwrap()];
        let run = index(&root, &output, &args);
        assert_eq!(run.status.code(), Some(0), "{run:?}");
        let json: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
        json["value"]["references"]["unresolved_reasons"].clone()
    };
    let reasons = publish();
    let want = serde_json::json!({"not-indexed": 9, "missing-target": 5, "outside-project": 1});
    assert_eq!(reasons, want);
    let found = states(&database);
    let found: Vec<(&str, &str)> = found.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect();
    assert_eq!(found, cases);

    assert_eq!(metalayer(&database, &["check"]).0, Some(0));
    // A target that goes away, and one that appears.
    fs::remove_file(root.join("img/deep/photo.jpg")).unwrap();
    write(&root, "img/gone.png", "x");
    let (code, check) = metalayer(&database, &["check"]);
    assert_eq!(code, Some(3), "{check}");
    assert_eq!(check["missing"], serde_json::json!(["img/deep/photo.jpg"]));
    assert_eq!(check["changed"], serde_json::json!(["img/gone.png"]));
    publish();
    assert_eq!(metalayer(&database, &["check"]).0, Some(0));
}

/// The first run of a project has no database yet. Its links to the files of the run have the
/// same state as in every later run, so `check` finds the index fresh.
#[test]
fn a_link_to_the_files_of_the_run_does_not_depend_on_an_earlier_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    fs::create_dir_all(root.join(".store")).unwrap();
    let cases = [
        "[a](../.store/)",
        "[b](../.store/layer.sqlite)",
        "[c](../index.scip)",
    ];
    write(&root, "notes/Links.md", cases.join("\n"));
    let database = root.join(".store/layer.sqlite");
    let args = ["--metalayer", database.to_str().unwrap()];
    for _ in 0..2 {
        let run = index(&root, &root.join("index.scip"), &args);
        assert_eq!(run.status.code(), Some(0), "{run:?}");
        let found = states(&database);
        let found: Vec<(&str, &str)> = found.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect();
        assert_eq!(found, cases.map(|link| (link, "unindexed")));
        assert_eq!(metalayer(&database, &["check"]).0, Some(0));
    }
}

/// Reference links and percent codes lead where the inline link leads.
#[test]
fn reference_links_and_percent_codes_reach_their_targets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "notes/My Note.md", "# A part\n");
    write(&root, "notes/Plain.md", "text\n");
    write(&root, "notes/a%20b.md", "text\n");
    write(&root, "notes/c%20d.md", "text\n");
    write(&root, "notes/c d.md", "text\n");
    write(&root, "notes/é.md", "text\n");
    write(&root, "img/x%20y.png", "x");
    let cases = [
        ("[one][n]", "resolved", Some("notes/My Note.md")),
        ("[N][]", "resolved", Some("notes/My Note.md")),
        ("[n]", "resolved", Some("notes/My Note.md")),
        (
            "[a](My%20Note.md#A%20part)",
            "resolved",
            Some("notes/My Note.md"),
        ),
        ("[b](<My Note.md>)", "resolved", Some("notes/My Note.md")),
        ("[c](%C3%A9.md)", "resolved", Some("notes/é.md")),
        // Only the name as written exists.
        ("[d](a%20b.md)", "resolved", Some("notes/a%20b.md")),
        // Both exist: the decoded one wins.
        ("[e](c%20d.md)", "resolved", Some("notes/c d.md")),
        ("[f](c%2520d.md)", "resolved", Some("notes/c%20d.md")),
        ("[g](../img/x%20y.png)", "unindexed", None),
        ("[h](My%20Note.md#gone)", "missing", None),
        ("[i](Plain%FF.md)", "missing", None),
    ];
    let mut text: String = cases.iter().map(|(link, ..)| format!("{link}\n")).collect();
    text.push_str("[undefined] [x][undefined]\n\n[n]: My%20Note.md#a-part \"title\"\n");
    write(&root, "notes/Links.md", text);
    let database = dir.path().join("layer.sqlite");
    let args = ["--metalayer", database.to_str().unwrap()];
    let run = index(&root, &dir.path().join("index.scip"), &args);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    let found = states(&database);
    let found: Vec<(&str, &str, Option<&str>)> = found
        .iter()
        .map(|f| (f.0.as_str(), f.1.as_str(), f.2.as_deref()))
        .collect();
    assert_eq!(found, cases);
}

/// A tag in the text and a tag in the front matter are one symbol.
#[test]
fn an_inline_tag_is_the_tag_of_the_front_matter() {
    let found = links("---\ntags: [\"#area/sub\"]\n---\n# T #area/sub\ntext #area/sub `#no`\n");
    let tag = "scippy notes workspace . tags/`area/sub`.";
    let lines: Vec<(i32, &str)> = found.iter().map(|(l, f)| (*l, f.0.as_str())).collect();
    assert_eq!(lines, [(1, tag), (3, tag), (4, tag)]);
}

/// A link can leave out the extension of a note. `check` sees the note that it waits for.
#[test]
fn check_sees_a_new_note_that_a_link_names_without_its_extension() {
    for (link, note) in [
        ("[[Later]]", "notes/Later.md"),
        ("[[sub/Later]]", "sub/Later.md"),
        ("[a](Later)", "notes/Later.md"),
        ("[a](../v1.2)", "v1.2.md"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        write(&root, "notes/Links.md", link);
        let database = dir.path().join("layer.sqlite");
        let args = ["--metalayer", database.to_str().unwrap()];
        let run = index(&root, &dir.path().join("index.scip"), &args);
        assert_eq!(run.status.code(), Some(0), "{run:?}");
        assert_eq!(metalayer(&database, &["check"]).0, Some(0), "{link}");
        write(&root, note, "# Later\n");
        let (code, check) = metalayer(&database, &["check"]);
        assert_eq!(code, Some(3), "{link}: {check}");
        assert_eq!(check["changed"], serde_json::json!([note]), "{link}");
    }
}

/// What the annotations of a note hang on: `id:` with its id, or `path:` with its path.
fn note_key(database: &Path, note: &str) -> String {
    let (code, value) = metalayer(database, &["entity", note]);
    assert_eq!(code, Some(0), "{value}");
    value["locator"]["key"].as_str().unwrap().to_owned()
}

/// `scippy.toml` names the keys of the front matter that hold the id of a note. An edit of it
/// makes the index stale, and a file that is not valid fails the run.
#[test]
fn the_settings_of_the_project_name_the_id_of_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "a.md", "---\nid: plain\nzettel:\n  id: z1\n---\n");
    write(&root, "b.md", "---\nid: plain-b\n---\n");
    let database = dir.path().join("layer.sqlite");
    let args = ["--metalayer", database.to_str().unwrap()];
    let run = || index(&root, &dir.path().join("index.scip"), &args);
    let keys = |want: [&str; 2]| {
        let output = run();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(["a.md", "b.md"].map(|n| note_key(&database, n)), want);
        assert_eq!(metalayer(&database, &["check"]).0, Some(0));
    };
    keys(["id:plain", "id:plain-b"]);
    write(&root, "scippy.toml", "[notes]\nid_keys = [\"zettel.id\"]\n");
    let (code, check) = metalayer(&database, &["check"]);
    assert_eq!(
        (code, &check["changed"][0]),
        (Some(3), &"scippy.toml".into())
    );
    keys(["id:z1", "path:b.md"]);
    for wrong in ["[notes]\nid_key = \"id\"\n", "[note]\n", "id_keys"] {
        write(&root, "scippy.toml", wrong);
        let output = run();
        assert_eq!(output.status.code(), Some(1), "{wrong}: {output:?}");
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains("scippy.toml"), "{message}");
    }
}

/// The ignore file that git has for every project of the user hides notes too.
#[test]
fn the_global_ignore_file_of_git_hides_notes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "a.md", "# A\n");
    write(&root, "sub/private.md", "# P\n");
    let indexed = |config: &str| {
        let run = crate::common::scippy()
            .args(["index", "--json", "-o"])
            .arg(dir.path().join("index.scip"))
            .arg(&root)
            .env("HOME", dir.path().join(config))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(0), "{run:?}");
        let json: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
        json["value"]["files"]["indexed"].as_u64().unwrap()
    };
    write(dir.path(), "default/.config/git/ignore", "private.md\n");
    let excludes = dir.path().join("named/excludes");
    let config = format!("[core]\n\texcludesFile = {}\n", excludes.display());
    write(dir.path(), "named/excludes", "*.md\n!a.md\n");
    write(dir.path(), "named/.gitconfig", config);
    assert_eq!(indexed("none"), 2);
    assert_eq!(indexed("default"), 1);
    assert_eq!(indexed("named"), 1);
}
