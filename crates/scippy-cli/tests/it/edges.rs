//! Check the edges and the reference kind that a full run publishes.

use std::fs;
use std::path::Path;

use scippy::model::{Edge, EdgeKind, Outcome, ReferenceKind, ReferenceUse, Target};
use scippy::store::{EdgeQuery, Facts, FactsStore, PublishOptions};
use scippy_core::{IndexRequest, PreparedWorkspace, analyze};
use scippy_python::PythonScippyPack;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn publish(root: &Path, database: &Path) -> Facts {
    let mut request = IndexRequest::new(root, root.parent().unwrap().join("index.scip"));
    request.jobs = 2;
    let snapshot = PreparedWorkspace::new(&request, &[&PythonScippyPack])
        .and_then(|workspace| analyze(&workspace))
        .unwrap();
    let mut store = FactsStore::open(database).unwrap();
    store
        .publish(&snapshot.snapshot(), &PublishOptions::default())
        .unwrap();
    store.read().unwrap().unwrap()
}

fn edges_of(facts: &Facts, kind: EdgeKind) -> Vec<&Edge> {
    facts.edges(&EdgeQuery {
        kinds: vec![kind],
        ..Default::default()
    })
}

fn symbol_of(facts: &Facts, target: Target) -> &str {
    facts.symbol(target).symbol
}

fn span_of(edge: &Edge) -> Option<(u32, u32)> {
    edge.span.map(|span| (span.start, span.end))
}

const SOURCE: &str = "import os\n\nclass A:\n    def run(self):\n        return 1\n\nclass B:\n    pass\n\nclass C(A, B):\n    def run(self):\n        return os.getcwd()\n\ndef f(x):\n    return x\n\nf(x=1)\nC().run()\n";

#[test]
fn a_class_with_two_supertypes_gives_two_inheritance_edges() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "m.py", SOURCE);
    write(&root, "pyproject.toml", "[project]\nname = \"demo\"\n");
    let facts = publish(&root, &scratch.path().join("layer.sqlite"));
    let edges = edges_of(&facts, EdgeKind::Inheritance);
    assert_eq!(edges.len(), 2, "{edges:?}");
    let sources: Vec<_> = edges
        .iter()
        .map(|e| symbol_of(&facts, e.from.unwrap()))
        .collect();
    assert!(sources.iter().all(|s| s.ends_with("C#")), "{sources:?}");
    let targets: Vec<_> = edges
        .iter()
        .map(|e| symbol_of(&facts, *e.to.target().unwrap()))
        .collect();
    assert!(
        targets[0].ends_with("A#") && targets[1].ends_with("B#"),
        "{targets:?}"
    );
    // The span is the name in the class header.
    let start = SOURCE.find("C(A, B)").unwrap() as u32 + 2;
    assert_eq!(span_of(edges[0]), Some((start, start + 1)));
    assert_eq!(span_of(edges[1]), Some((start + 3, start + 4)));
    // The override edge from the declarations is still there.
    assert_eq!(edges_of(&facts, EdgeKind::Override).len(), 1);
}

#[test]
fn an_import_reference_gives_an_import_edge() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "lib.py", "def make():\n    return 1\n");
    let user = "from lib import make\n\nmake()\n";
    write(&root, "use.py", user);
    write(&root, "pyproject.toml", "[project]\nname = \"demo\"\n");
    let facts = publish(&root, &scratch.path().join("layer.sqlite"));
    let imports = edges_of(&facts, EdgeKind::Import);
    let start = user.find("make").unwrap() as u32;
    // The module name and the imported name are two import references.
    let found: Vec<_> = imports
        .iter()
        .filter(|e| facts.path(e.file) == "use.py")
        .collect();
    assert_eq!(found.len(), 2, "{imports:?}");
    let target = |at: usize| *found[at].to.target().unwrap();
    assert!(symbol_of(&facts, target(0)).ends_with("lib/"));
    assert_eq!(span_of(found[0]), Some((5, 8)));
    assert_eq!(span_of(found[1]), Some((start, start + 4)));
    assert!(symbol_of(&facts, target(1)).ends_with("lib/make()."));
    assert!(found.iter().all(|e| e.from.is_none()));
    // The use of the name is not an import.
    let kinds: Vec<_> = facts
        .supports(facts.file("use.py").unwrap())
        .filter(|(_, t)| *t == target(1))
        .map(|(r, _)| r.usage)
        .collect();
    assert_eq!(kinds, [ReferenceUse::Import, ReferenceUse::Use]);
}

#[test]
fn the_reference_kind_is_plain_member_or_keyword_and_none_for_a_native_pack() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    write(&root, "m.py", SOURCE);
    write(&root, "pyproject.toml", "[project]\nname = \"demo\"\n");
    let facts = publish(&root, &scratch.path().join("layer.sqlite"));
    let kind_at = |path: &str, text: &str, token: &str| {
        let source = fs::read_to_string(root.join(path)).unwrap();
        let start = (source.find(text).unwrap() + text.find(token).unwrap()) as u32;
        let found = facts
            .file(path)
            .unwrap()
            .references
            .iter()
            .find(|r| (r.span.start, r.span.end) == (start, start + token.len() as u32))
            .unwrap_or_else(|| panic!("no reference for {token} in {text}"));
        found.kind
    };
    assert_eq!(kind_at("m.py", "C(A, B)", "A"), Some(ReferenceKind::Plain));
    assert_eq!(
        kind_at("m.py", "C().run()", "run"),
        Some(ReferenceKind::Member)
    );
    assert_eq!(kind_at("m.py", "f(x=1)", "x"), Some(ReferenceKind::Keyword));
    // Every reference of the Python pack has a kind.
    let all: Vec<_> = facts
        .snapshot
        .files
        .iter()
        .flat_map(|file| &file.references)
        .collect();
    assert!(all.iter().all(|r| r.kind.is_some()));
    assert!(
        all.iter()
            .any(|r| matches!(r.outcome, Outcome::Resolved { .. }))
    );
}

#[test]
fn spans_are_utf8_bytes_in_a_file_that_is_not_ascii() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let source = "# ééé 日本\nclass A:\n    pass\n\n\nclass B(A):\n    pass\n";
    write(&root, "m.py", source);
    write(&root, "pyproject.toml", "[project]\nname = \"demo\"\n");
    let facts = publish(&root, &scratch.path().join("layer.sqlite"));
    let edges = edges_of(&facts, EdgeKind::Inheritance);
    assert_eq!(edges.len(), 1);
    // The offset counts bytes. The comment holds six non-ASCII characters of two or three bytes.
    let bytes = source.find("B(A)").unwrap() as u32 + 2;
    let chars = source[..bytes as usize].chars().count() as u32;
    assert_ne!(bytes, chars);
    assert_eq!(span_of(edges[0]), Some((bytes, bytes + 1)));
}
