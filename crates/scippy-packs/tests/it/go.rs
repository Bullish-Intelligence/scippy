//! The Go pack on small modules: every reference and its target, and the symbols.
//!
//! `shapes` is ordinary code, and `traps` is rare code that can mislead a resolver. A golden
//! file lists one reference for each line. Set `UPDATE_GOLDEN=1` to rewrite it.

use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{IndexRequest, PreparedWorkspace, ProjectRelativePath, analyze};
use scippy_engine::{Inventory, LinkedFacts, Outcome, Pack, PackSource, RawFile, Target};

use crate::harness;

fn folder(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packs/go")
        .join(name)
}

/// The files of the fixture that the pack takes, in the order of their paths.
fn files(pack: &Pack, dir: &Path, prefix: &str, out: &mut Vec<RawFile>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(Result::unwrap).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().into_string().unwrap();
        let path = format!("{prefix}{name}");
        if pack.skips(&name) {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            files(pack, &entry.path(), &format!("{path}/"), out);
        } else if pack.claims_name(&name).is_some() {
            out.push(RawFile {
                path: ProjectRelativePath::new(&path).unwrap(),
                bytes: fs::read(entry.path()).unwrap(),
            });
        }
    }
}

/// `path:line:column text -> answer` for every reference of a fixture.
fn rows(fixture: &str) -> String {
    let source = PackSource::read_dir(&folder("")).expect("the pack folder reads");
    let pack = Pack::load(&source, &scippy_packs::grammars()).expect("the pack loads");
    let pack = std::sync::Arc::new(pack);
    let mut raw = Vec::new();
    files(&pack, &folder("fixtures").join(fixture), "", &mut raw);
    let inventory = Inventory::new(pack, raw).expect("no path twice");
    let parsed = inventory.parse().expect("every file parses");
    let linked = LinkedFacts::link(parsed);
    let path = |file| inventory.file(file).path().as_str().to_owned();
    let place = |file, at: u32| {
        let before = &linked.file(file).text()[..at as usize];
        let line = before.matches('\n').count() + 1;
        let column = at as usize - before.rfind('\n').map_or(0, |n| n + 1);
        format!("{line}:{column}")
    };
    let entity = |e: &scippy_engine::Entity| {
        let sites = e.sites().iter().map(|s| {
            let d = linked.declaration(*s).expect("a declaration");
            let at = place(s.file(), d.name_span.start);
            format!("{}@{}:{at}", d.name, path(s.file()))
        });
        sites.collect::<Vec<_>>().join(" + ")
    };
    let mut rows = String::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let site = linked.site(id, one);
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => entity(e),
                Outcome::Resolved(Target::Module(f)) => format!("package {}", path(*f)),
                Outcome::Resolved(Target::Builtin(_)) => "builtin".to_owned(),
                Outcome::Resolved(_) => "outside".to_owned(),
                Outcome::Ambiguous(all) => {
                    let all: Vec<String> = all.iter().map(entity).collect();
                    format!("one of {}", all.join(", "))
                }
                Outcome::Unresolved(reason) => reason.code().to_owned(),
            };
            let at = place(id, site.span.start);
            rows.push_str(&format!("{}:{at} {} -> {answer}\n", path(id), site.text));
        }
    }
    rows
}

fn check(fixture: &str) {
    let golden = folder("golden").join(format!("{fixture}.txt"));
    let actual = rows(fixture);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        fs::create_dir_all(golden.parent().unwrap()).unwrap();
        fs::write(&golden, &actual).unwrap();
    }
    let expected = fs::read_to_string(&golden).expect("a golden file");
    assert_eq!(actual, expected, "run with UPDATE_GOLDEN=1 to update");
}

#[test]
fn every_reference_of_ordinary_code_has_its_target() {
    check("shapes");
}

#[test]
fn rare_code_gets_no_wrong_target() {
    check("traps");
}

fn index() -> harness::Indexed {
    harness::index_at(scippy_packs::go(), &folder("fixtures/shapes"))
}

#[test]
fn skipped_files_are_not_indexed_and_no_two_units_share_a_symbol() {
    let indexed = index();
    let mut documents: Vec<&str> = indexed
        .index
        .documents
        .iter()
        .map(|d| d.relative_path.as_str())
        .collect();
    documents.sort_unstable();
    assert_eq!(
        documents,
        [
            "examples/a/main.go",
            "examples/a/util/util.go",
            "examples/b/main.go",
            "examples/b/util/util.go",
            "format/format.go",
            "forms/forms.go",
            "shape/build_linux.go",
            "shape/build_windows.go",
            "shape/init.go",
            "shape/methods.go",
            "shape/more.go",
            "shape/shape.go",
            "shape/shape_test.go",
            "tools/gen.go",
            "tools/one.go",
        ]
    );
    assert_eq!(indexed.report.diagnostics, []);
}

#[test]
fn a_package_has_one_symbol_and_a_method_stands_in_its_type() {
    let indexed = index();
    let of = |path: &str, context: &str, word: &str| {
        let found = indexed.symbols_of(path, context, word);
        assert_eq!(found.len(), 1, "{path}: {context}: {found:?}");
        found[0].to_owned()
    };
    let shape = "scippy gomod example.com/shapes . `example.com/shapes/shape`/";
    // Each file of a package names the package, and they are one symbol.
    for file in ["shape/shape.go", "shape/methods.go", "shape/init.go"] {
        assert_eq!(of(file, "package shape", "shape"), shape);
    }
    // A test package has a namespace of its own.
    assert_eq!(
        of("shape/shape_test.go", "package shape_test", "shape_test"),
        format!("{shape}shape_test/")
    );
    // A method of another file is in its type.
    assert_eq!(
        of("shape/shape.go", "s.Area()", "Area"),
        format!("{shape}Shape#Area().")
    );
    assert_eq!(
        of("shape/methods.go", ") Area()", "Area"),
        format!("{shape}Rect#Area().")
    );
    assert_eq!(
        of("shape/shape.go", "format.Error(err)", "Error"),
        "scippy gomod example.com/shapes . `example.com/shapes/format`/Error()."
    );
}

#[test]
fn a_copy_of_a_module_has_symbols_of_its_own_and_resolves_to_itself() {
    let indexed = index();
    let start = |copy: &str| {
        let used = indexed.symbols_of(&format!("examples/{copy}/main.go"), "util.Start", "Start");
        let util = format!("examples/{copy}/util/util.go");
        assert_eq!(used, indexed.symbols_of(&util, "func Start", "Start"));
        used[0].to_owned()
    };
    assert_ne!(start("a"), start("b"));
}

#[test]
fn a_field_of_a_type_without_a_name_is_local() {
    let indexed = index();
    let local = |context: &str, word: &str| {
        let found = indexed.symbols_of("shape/more.go", context, word);
        assert!(found[0].starts_with("local "), "{found:?}");
        found[0].to_owned()
    };
    assert_ne!(
        local("defaults = []struct{ name", "name"),
        local("others = []struct{ name", "name")
    );
    local("\t\tPort int", "Port");
}

const BASE: &str = "\
package m

func Top(a, b int) int {
\ttotal := a + b
\treturn total
}
";

/// The signature and body digests of `Top` in a module of one file.
fn digests(source: &str) -> (Option<String>, Option<String>) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("m.go"), source).unwrap();
    let request = IndexRequest::new(&root, scratch.path().join("index.scip"));
    let result = PreparedWorkspace::new(&request, &[scippy_packs::go()])
        .and_then(|workspace| analyze(&workspace))
        .unwrap();
    let entity = result.snapshot().entities.iter().find(|e| e.name == "Top");
    let digests = entity.and_then(|e| e.digests.clone()).expect("digests");
    (digests.signature, digests.body)
}

#[test]
fn a_comment_keeps_the_digests_and_a_body_edit_changes_the_body_digest() {
    let base = digests(BASE);
    let comment = BASE.replace("\treturn", "\t// Say so.\n\treturn");
    assert_eq!(digests(&comment), base);
    let edited = digests(&BASE.replace("a + b", "a - b"));
    assert_eq!(edited.0, base.0);
    assert_ne!(edited.1, base.1);
}
