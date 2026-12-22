//! Gate 6 conformance checks through the `scippy` binary.

use crate::common;

use std::fs;
use std::path::Path;
use std::process::Output;

use protobuf::Message;
use scip::types::{Index, SymbolRole};

fn scippy(args: &[&str]) -> Output {
    common::scippy().args(args).output().unwrap()
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn index_root(root: &Path, out: &Path) -> Index {
    let output = scippy(&["index", root.to_str().unwrap(), "-o", out.to_str().unwrap()]);
    assert!(output.status.success(), "{output:?}");
    Index::parse_from_bytes(&fs::read(out).unwrap()).unwrap()
}

fn defined(index: &Index, path: &str, name: &str) -> String {
    let document = index
        .documents
        .iter()
        .find(|d| d.relative_path == path)
        .unwrap_or_else(|| panic!("no document {path}"));
    document
        .symbols
        .iter()
        .find(|s| s.display_name == name)
        .unwrap_or_else(|| panic!("no symbol {name} in {path}"))
        .symbol
        .clone()
}

fn references(index: &Index, path: &str, symbol: &str) -> usize {
    index
        .documents
        .iter()
        .find(|d| d.relative_path == path)
        .unwrap()
        .occurrences
        .iter()
        .filter(|o| o.symbol == symbol && o.symbol_roles & SymbolRole::Definition as i32 == 0)
        .count()
}

fn aliased_import_tree(root: &Path, order: &[&str]) {
    for file in order {
        match *file {
            "py_lib" => write(
                root,
                "src/services.py",
                "def process(value):\n    return value\n",
            ),
            "py_app" => write(
                root,
                "src/app.py",
                "from services import process as run\nresult = run(1)\n",
            ),
            other => panic!("{other}"),
        }
    }
}

#[test]
fn python_resolves_an_aliased_import_through_one_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("p");
    aliased_import_tree(&root, &["py_lib", "py_app"]);
    let index = index_root(&root, &dir.path().join("index.scip"));
    let languages: Vec<_> = index
        .documents
        .iter()
        .map(|d| d.language.as_str())
        .collect();
    assert!(languages.contains(&"Python"));
    let symbol = defined(&index, "src/services.py", "process");
    assert_eq!(references(&index, "src/app.py", &symbol), 2);
}

#[test]
fn cross_file_output_does_not_depend_on_the_creation_order_or_the_root() {
    let dir = tempfile::tempdir().unwrap();
    let forward = ["py_lib", "py_app"];
    let backward = ["py_app", "py_lib"];
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    aliased_import_tree(&one, &forward);
    aliased_import_tree(&two, &backward);
    let mut first = index_root(&one, &dir.path().join("one.scip"));
    let mut second = index_root(&two, &dir.path().join("two.scip"));
    let symbol = defined(&first, "src/services.py", "process");
    assert_eq!(references(&first, "src/app.py", &symbol), 2);
    first.metadata.as_mut().unwrap().project_root.clear();
    second.metadata.as_mut().unwrap().project_root.clear();
    assert_eq!(
        first.write_to_bytes().unwrap(),
        second.write_to_bytes().unwrap()
    );
}
