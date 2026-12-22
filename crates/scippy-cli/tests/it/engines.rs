//! The Python pack indexes one small project: definitions, links, overrides, syntax errors and
//! ignored files.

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

/// Index `root`. Return the index and the process output.
fn index(root: &Path) -> (Index, Output) {
    let output = root.join("out.scip");
    let run = common::scippy()
        .args(["index", root.to_str().unwrap(), "--output"])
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
        _ => Vec::new(),
    }
}

#[test]
fn the_pack_gives_the_expected_definitions_and_links() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (scippy, _) = index(dir.path());
    let definitions = occurrences(&scippy, true);
    assert!(definitions.len() > 5, "{definitions:?}");
    let links = [
        ((0, 21, 25), "scippy python demo 1 app/base/Base#"),
        ((0, 27, 33), "scippy python demo 1 app/base/helper()."),
        ((3, 12, 16), "scippy python demo 1 app/base/Base#"),
        ((5, 15, 21), "scippy python demo 1 app/base/helper()."),
    ];
    let references = occurrences(&scippy, false);
    for ((line, start, end), symbol) in links {
        let found = references.iter().any(|(path, range, s)| {
            path == "app/main.py"
                && range[0] == line
                && range[1] == start
                && range[2] == end
                && s == symbol
        });
        assert!(found, "no link to {symbol} at line {line}: {references:?}");
    }
}

#[test]
fn the_pack_reports_a_file_with_a_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (_, run) = index(dir.path());
    assert_eq!(run.status.code(), Some(common::EXIT_INCOMPLETE));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("syntax-error") && stderr.contains("broken.py"),
        "{stderr}"
    );
}

#[test]
fn an_ignored_file_is_not_indexed() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (index, _) = index(dir.path());
    let paths: Vec<_> = index
        .documents
        .iter()
        .map(|d| d.relative_path.as_str())
        .collect();
    assert!(paths.contains(&"app/main.py"), "{paths:?}");
    assert!(
        !paths.iter().any(|p| p.contains("node_modules")),
        "{paths:?}"
    );
}

#[test]
fn the_pack_reads_the_manifest_of_a_nested_package() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"1\"\n",
    );
    write(
        root,
        "tools/pkg/pyproject.toml",
        "[tool.setuptools.package-dir]\n\"\" = \"lib\"\n",
    );
    write(root, "tools/pkg/lib/inner/__init__.py", "");
    write(
        root,
        "tools/pkg/lib/inner/core.py",
        "def work():\n    return 1\n",
    );
    write(
        root,
        "tools/pkg/app.py",
        "from inner.core import work\n\nwork()\n",
    );
    let (index, _) = index(root);
    let links: Vec<_> = occurrences(&index, false)
        .into_iter()
        .filter(|(path, range, _)| path == "tools/pkg/app.py" && range[0] == 2)
        .map(|(_, _, symbol)| symbol)
        .collect();
    assert_eq!(
        links,
        ["scippy python demo 1 tools/pkg/lib/inner/core/work()."]
    );
}

fn implementations(index: &Index) -> BTreeSet<(String, String)> {
    index
        .documents
        .iter()
        .flat_map(|d| &d.symbols)
        .flat_map(|s| {
            s.relationships
                .iter()
                .filter(|r| r.is_implementation)
                .map(|r| (s.symbol.clone(), r.symbol.clone()))
        })
        .collect()
}

#[test]
fn the_pack_gives_override_relationships() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (scippy, _) = index(dir.path());
    let expected = BTreeSet::from([(
        "scippy python demo 1 app/main/Child#run().".to_owned(),
        "scippy python demo 1 app/base/Base#run().".to_owned(),
    )]);
    assert_eq!(implementations(&scippy), expected);
}

#[test]
fn the_engine_gives_the_reason_for_a_reference_without_a_target() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "m.py", "def f():\n    return undefined_name\n");
    let run = common::scippy()
        .args(["index", dir.path().to_str().unwrap(), "--json", "--output"])
        .arg(dir.path().join("out.scip"))
        .output()
        .unwrap();
    assert!(
        common::finished(&run),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    let reasons = &json["value"]["references"]["unresolved_reasons"];
    assert_eq!(reasons["no-binding"], 1, "{reasons}");
}

fn definitions_of(source: &str) -> BTreeSet<(Vec<i32>, String)> {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "m.py", source);
    let (index, _) = index(dir.path());
    occurrences(&index, true)
        .into_iter()
        .map(|(_, range, symbol)| (range, symbol))
        .collect()
}

#[test]
fn the_parameter_of_a_lambda_gets_a_local_symbol() {
    let source = "def f(item):
    g = lambda item: item
    h = lambda a: (lambda b: a + b)
    return [x for x in item], (y for y in item), {k: v for k, v in item}


class C:
    base = 3
    q = lambda self, n: n

    def m(self, size=base):
        return size


top = lambda t: t
squares = [i for i in range(3)]
pairs = (j for j in range(3))
";
    let scippy = definitions_of(source);
    let at = |line: i32, column: i32| {
        scippy
            .iter()
            .find(|(range, _)| range[0] == line && range[1] == column)
            .map(|(_, symbol)| symbol.as_str())
            .unwrap_or_default()
    };
    for (line, column) in [(1, 15), (2, 15), (2, 26), (8, 21), (14, 13)] {
        assert!(
            at(line, column).starts_with("local "),
            "{line}:{column} {}",
            at(line, column)
        );
    }
    assert_eq!(at(0, 6), "scippy python workspace . m/f().(item)");
}

#[test]
fn a_default_value_in_a_class_body_names_a_class_variable() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "m.py",
        "class C:\n    base = 3\n\n    def m(self, size=base):\n        return size\n",
    );
    let (index, _) = index(dir.path());
    let links: Vec<_> = occurrences(&index, false)
        .into_iter()
        .filter(|(_, range, _)| range[0] == 3 && range[1] == 21)
        .map(|(_, _, symbol)| symbol)
        .collect();
    assert_eq!(links, ["scippy python workspace . m/C#base."]);
}

fn symbol_at(index: &Index, line: i32, start: i32) -> Option<String> {
    occurrences(index, false)
        .into_iter()
        .find(|(path, range, _)| path == "m.py" && range[0] == line && range[1] == start)
        .map(|(_, _, symbol)| symbol)
}

#[test]
fn a_name_of_the_standard_library_gets_the_expected_symbol() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "m.py",
        "from typing import Optional\nimport json\n\n\ndef f(x: Optional[int]) -> str:\n    return json.dumps(x)\n",
    );
    let (scippy, _) = index(dir.path());
    let optional = symbol_at(&scippy, 0, 19).unwrap();
    assert!(optional.ends_with(" typing/Optional."), "{optional}");
    assert_eq!(symbol_at(&scippy, 4, 9), Some(optional));
    let dumps = symbol_at(&scippy, 5, 16).unwrap();
    assert!(dumps.ends_with(" json/dumps."), "{dumps}");
}

#[test]
fn the_pack_names_a_module_that_is_not_in_the_library_by_its_first_name() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "m.py", "import numpy as np\n\nnp.array(1)\n");
    let (scippy, _) = index(dir.path());
    let module = symbol_at(&scippy, 0, 7).expect("the import names the module");
    assert_eq!(module, "scippy python numpy . numpy/");
    let name = symbol_at(&scippy, 2, 3).expect("the first member names a name");
    assert_eq!(name, "scippy python numpy . numpy/array.");
}
