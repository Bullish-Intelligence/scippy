//! Guard: the core knows no node kind of a language pack.
//!
//! A pack names its node kinds in its own queries and code. The core reads captures, not
//! grammar kinds. This test scans the source of the core for Python node kinds.

use std::fs;
use std::path::Path;

/// Node kinds of the Python grammar that no other language shares by name.
const PYTHON_KINDS: &[&str] = &[
    "class_definition",
    "function_definition",
    "decorated_definition",
    "decorator",
    "parenthesized_expression",
    "typed_parameter",
    "default_parameter",
    "typed_default_parameter",
    "list_splat_pattern",
    "dictionary_splat_pattern",
    "import_from_statement",
    "future_import_statement",
    "aliased_import",
    "relative_import",
    "wildcard_import",
    "pass_statement",
    "expression_statement",
];

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).expect("a readable source folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn the_core_holds_no_python_node_kind() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    assert!(files.len() > 10, "the scan found the source files");
    let mut found = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a UTF-8 source file");
        for kind in PYTHON_KINDS {
            // A kind appears as a string literal, or as a node in a query.
            for needle in [format!("\"{kind}\""), format!("({kind}")] {
                if text.contains(&needle) {
                    found.push(format!("{}: {needle}", file.display()));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "Python node kinds in the core: {found:#?}"
    );
}
