//! The two Python engines index one small project. They give the same definitions with the same
//! symbols and the same links. The Scippy engine reports a file with a syntax error, and it
//! never indexes an ignored file.

use crate::common;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Output;

use protobuf::Message;
use scip::types::{Index, SymbolRole, occurrence::Typed_range};

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn project(root: &Path) {
    write(
        root,
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"1\"\n",
    );
    write(root, "app/__init__.py", "");
    write(
        root,
        "app/base.py",
        "class Base:\n    def run(self):\n        return helper()\n\n\ndef helper():\n    return 1\n",
    );
    write(
        root,
        "app/main.py",
        "from app.base import Base, helper\n\n\nclass Child(Base):\n    def run(self):\n        return helper()\n\n\ndef go():\n    return len([Child().run()])\n",
    );
    write(root, "broken.py", "def (:\n");
    write(root, "node_modules/dep.py", "def dep():\n    return 1\n");
}

/// Index `root` with `engine`. Return the index and the process output.
fn index(root: &Path, engine: &str) -> (Index, Output) {
    let output = root.join(format!("{engine}.scip"));
    let run = common::scippy()
        .args([
            "index",
            root.to_str().unwrap(),
            "--engine",
            engine,
            "--output",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        common::finished(&run),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let index = Index::parse_from_bytes(&fs::read(&output).unwrap()).unwrap();
    (index, run)
}

/// The occurrences of the index as (path, range, symbol), for the definitions or the references.
fn occurrences(index: &Index, definitions: bool) -> BTreeSet<(String, Vec<i32>, String)> {
    index
        .documents
        .iter()
        .flat_map(|d| d.occurrences.iter().map(move |o| (d, o)))
        .filter(|(_, o)| (o.symbol_roles & SymbolRole::Definition as i32 != 0) == definitions)
        .map(|(d, o)| (d.relative_path.clone(), range(o), o.symbol.clone()))
        .collect()
}

/// The range of an occurrence: line, first column, and last column. A range over several lines
/// has the line and the column of both ends.
fn range(occurrence: &scip::types::Occurrence) -> Vec<i32> {
    match &occurrence.typed_range {
        Some(Typed_range::SingleLineRange(r)) => vec![r.line, r.start_character, r.end_character],
        Some(Typed_range::MultiLineRange(r)) => {
            vec![r.start_line, r.start_character, r.end_line, r.end_character]
        }
        None => Vec::new(),
    }
}

#[test]
fn both_engines_give_the_same_definitions_and_the_expected_links() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (stack, _) = index(dir.path(), "stack-graphs");
    let (scippy, _) = index(dir.path(), "scippy");
    // Only the Scippy engine keeps the file with the syntax error: its facts stay.
    let definitions = |index: &Index| -> BTreeSet<_> {
        occurrences(index, true)
            .into_iter()
            .filter(|(path, _, _)| path != "broken.py")
            .collect()
    };
    assert!(definitions(&stack).len() > 5, "{:?}", definitions(&stack));
    assert_eq!(definitions(&scippy), definitions(&stack));
    // The links: `helper` and `Base` in `app/main.py` name the declarations in `app/base.py`.
    let links = [
        ((3, 0, 8), "scippy python demo 1 app/base/helper()."),
        ((3, 12, 16), "scippy python demo 1 app/base/Base#"),
        ((5, 15, 21), "scippy python demo 1 app/base/helper()."),
    ];
    for (name, index) in [("stack-graphs", &stack), ("scippy", &scippy)] {
        let references = occurrences(index, false);
        for ((line, start, end), symbol) in links {
            let found = references.iter().any(|(path, range, s)| {
                path == "app/main.py"
                    && range[0] == line
                    && range[1] == start
                    && range[2] == end
                    && s == symbol
            });
            assert!(
                found,
                "{name}: no link to {symbol} at line {line}: {references:?}"
            );
        }
    }
}

#[test]
fn the_scippy_engine_reports_a_file_with_a_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (_, run) = index(dir.path(), "scippy");
    assert_eq!(run.status.code(), Some(common::EXIT_INCOMPLETE));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("syntax-error") && stderr.contains("broken.py"),
        "{stderr}"
    );
}

#[test]
fn an_ignored_file_is_not_indexed_by_either_engine() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    for engine in ["stack-graphs", "scippy"] {
        let (index, _) = index(dir.path(), engine);
        let paths: Vec<_> = index
            .documents
            .iter()
            .map(|d| d.relative_path.as_str())
            .collect();
        assert!(paths.contains(&"app/main.py"), "{engine}: {paths:?}");
        assert!(
            !paths.iter().any(|p| p.contains("node_modules")),
            "{engine}: {paths:?}"
        );
    }
}
