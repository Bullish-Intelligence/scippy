//! The SCIP file of the facade is the one that the command line writes.

use std::fs;
use std::path::Path;

use protobuf::Message;
use scip::types::{Document, Index, Occurrence, SymbolRole};
use scippy::Scippy;
use scippy_core::{IndexRequest, PreparedWorkspace, RootMode, analyze};

const FILES: [(&str, &str); 9] = [
    (
        "app/base.py",
        "from abc import ABC\n\n\nclass Base(ABC):\n    def run(self):\n        step = 1\n        return step\n",
    ),
    (
        "app/child.py",
        "import json\n\nfrom app.base import Base\n\n\nclass Child(Base):\n    def run(self):\n        step = json.dumps(2)\n        return step\n",
    ),
    (
        "app/union.py",
        "class A:\n    items = 1\n\n\nclass B:\n    items = 2\n\n\ndef use(e: A | B):\n    return e.items\n",
    ),
    ("app/fast.py", "def load(): ...\n"),
    ("app/slow.py", "def load(): ...\n"),
    (
        "app/pick.py",
        "try:\n    from app.fast import load\nexcept ImportError:\n    from app.slow import load\n\nload()\n",
    ),
    ("notes/one.md", "# One\n\nSee [[two#Part]].\n"),
    ("notes/two.md", "# Two\n\n## Part\n\nText.\n"),
    (
        "src/lib.rs",
        "pub struct Thing;\n\nimpl Thing {\n    pub fn go(&self) -> u8 {\n        let step = 1;\n        step\n    }\n}\n",
    ),
];

fn project(root: &Path) {
    for (path, text) in FILES {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn document<'a>(index: &'a Index, path: &str) -> &'a Document {
    let found = index.documents.iter().find(|d| d.relative_path == path);
    found.unwrap_or_else(|| panic!("no document {path}"))
}

/// The occurrences that start at the `nth` (from 0) place of `text` in the file.
fn at<'a>(index: &'a Index, path: &str, text: &str, nth: usize) -> Vec<&'a Occurrence> {
    let source = FILES.iter().find(|f| f.0 == path).unwrap().1;
    let byte = source.match_indices(text).nth(nth).unwrap().0;
    let line = source[..byte].matches('\n').count() as i32;
    let column = (byte - source[..byte].rfind('\n').map_or(0, |n| n + 1)) as i32;
    document(index, path)
        .occurrences
        .iter()
        .filter(|o| start(o) == (line, column))
        .collect()
}

fn start(o: &Occurrence) -> (i32, i32) {
    use scip::types::occurrence::Typed_range::{MultiLineRange, SingleLineRange};
    match &o.typed_range {
        Some(SingleLineRange(r)) => (r.line, r.start_character),
        Some(MultiLineRange(r)) => (r.start_line, r.start_character),
        _ => (o.range[0], o.range[1]),
    }
}

fn is_definition(o: &Occurrence) -> bool {
    o.symbol_roles & SymbolRole::Definition as i32 != 0
}

#[test]
fn the_facade_and_the_command_line_path_write_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let indexed = Scippy::open(dir.path()).index().unwrap();
    let mut request = IndexRequest::new(dir.path(), dir.path().join("index.scip"));
    request.root_mode = RootMode::All;
    let workspace = PreparedWorkspace::new(&request, &Scippy::packs()).unwrap();
    let result = analyze(&workspace).unwrap();
    assert_eq!(
        indexed.scip_bytes().unwrap(),
        result.scip_bytes().unwrap(),
        "one encoder"
    );
    let output = tempfile::tempdir().unwrap();
    let file = output.path().join("out.scip");
    indexed.write_scip(&file).unwrap();
    assert_eq!(fs::read(&file).unwrap(), result.scip_bytes().unwrap());
}

#[test]
fn the_scip_file_of_the_facade_holds_every_kind_of_symbol() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let indexed = Scippy::open(dir.path()).index().unwrap();
    let index = Index::parse_from_bytes(indexed.scip_bytes().unwrap()).unwrap();

    // The local names of two files have symbols of their own files.
    for path in ["app/base.py", "app/child.py", "src/lib.rs"] {
        let step = at(&index, path, "step", 0);
        assert_eq!(step.len(), 1, "{path}");
        assert!(step[0].symbol.starts_with("local "), "{path}");
        assert!(is_definition(step[0]), "{path}");
        let info = document(&index, path).symbols.iter();
        assert_eq!(info.filter(|s| s.symbol == step[0].symbol).count(), 1);
    }

    // A name outside the project has a reference and a symbol.
    let dumps = at(&index, "app/child.py", "dumps", 0);
    assert_eq!(dumps.len(), 1);
    let external = index.external_symbols.iter();
    assert_eq!(external.filter(|s| s.symbol == dumps[0].symbol).count(), 1);

    // An override names the method that it implements.
    let run = &at(&index, "app/child.py", "run", 0)[0].symbol;
    let base_run = &at(&index, "app/base.py", "run", 0)[0].symbol;
    let child = document(&index, "app/child.py");
    let info = child.symbols.iter().find(|s| s.symbol == *run).unwrap();
    assert!(
        info.relationships
            .iter()
            .any(|r| r.symbol == *base_run && r.is_implementation)
    );

    // A member of a union has an occurrence for each class. A name that two imports compete for
    // has none.
    assert_eq!(at(&index, "app/union.py", "items", 2).len(), 2);
    assert!(at(&index, "app/pick.py", "load", 2).is_empty());

    // The link of a note reaches the heading.
    let part = at(&index, "notes/two.md", "Part", 0);
    let link = document(&index, "notes/one.md").occurrences.iter();
    assert_eq!(part.len(), 1);
    assert!(link.into_iter().any(|o| o.symbol == part[0].symbol));
}
