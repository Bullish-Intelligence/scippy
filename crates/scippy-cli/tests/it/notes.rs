//! Notes and code in one project: the links of the notes in the SCIP index, and the effect of
//! the notes on the run.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use protobuf::Message;
use scip::types::{Index, SymbolRole};

fn write(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn index(root: &Path, output: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scippy"))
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
            assert!(defined.contains(&o.symbol.as_str()), "{}", o.symbol);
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
            "Setup/",
            "`Setup (2)`/",
            "`Setup (3)`/",
            "Setup/",
            "`Setup (2)`/"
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
