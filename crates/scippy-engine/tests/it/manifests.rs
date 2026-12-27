//! Manifests with a grammar, prefixes of module paths, and the packages that a manifest requires.
//!
//! The pack is small: `name = "a/b"` imports the module path `a/b` as `name`, and each test reads
//! the answer for the use of `name`.

use std::sync::Arc;

use scippy_engine::{
    Grammar, Grammars, Inventory, LinkedFacts, Listing, Outcome, Pack, PackError, PackSource,
    RawFile, Target,
};
use scippy_model::{InputLoss, LossReason, ProjectRelativePath};

const IMPORTS: &str = "(expression_statement (assignment
  left: (identifier) @import.name
  right: (string (string_content) @import.module))) @import
(call function: (identifier) @reference)
";

const MANIFEST: &str = "(module_directive (module_path) @module)
(require_spec path: (module_path) @require.name version: (version) @require.version)
";

fn table(templates: &str, manifest: &str) -> String {
    format!(
        r#"[pack]
id = "folders"
name = "Folders"
grammar = "python"
extensions = [".py"]
queries = ["imports.scm"]

[unit]
of = "folder"

[paths]
separator = "/"
climb = "."
templates = {templates}
steps = ["external", "roots"]
external = ["std"]

[[paths.manifests]]
file = "go.mod"
{manifest}
"#
    )
}

const GOMOD: &str = r#"grammar = "gomod"
query = "manifest.scm"
prefix = "module"
requirements = { list = "require", name = "name", version = "version" }"#;

fn grammars() -> Grammars {
    Grammars::new()
        .with("python", Grammar::new(tree_sitter_python::LANGUAGE))
        .with("gomod", Grammar::new(tree_sitter_gomod_orchard::LANGUAGE))
}

fn source(table: String, manifest_query: &str) -> PackSource {
    PackSource {
        table,
        queries: vec![
            ("imports.scm".to_owned(), IMPORTS.to_owned()),
            ("manifest.scm".to_owned(), manifest_query.to_owned()),
        ],
        builtin_classes: None,
    }
}

fn load(templates: &str) -> Arc<Pack> {
    let source = source(table(templates, GOMOD), MANIFEST);
    Arc::new(Pack::load(&source, &grammars()).expect("the pack loads"))
}

/// The answer for each import that the file `path` uses with `name()`, as `name: answer`, and the
/// losses of the inventory.
fn answers(pack: Arc<Pack>, files: &[(&str, &str)], path: &str) -> (Vec<String>, Vec<InputLoss>) {
    let raw = files.iter().map(|(path, text)| RawFile {
        path: ProjectRelativePath::new(path).expect("a project path"),
        bytes: text.as_bytes().to_vec(),
    });
    let inventory = Inventory::new(pack, raw.collect()).expect("no path twice");
    let linked = LinkedFacts::link(inventory.parse().expect("every file parses"));
    let file = inventory.id_of(path).expect("a file of the inventory");
    let rows = linked.references(file).iter().map(|one| {
        let text = linked.site(file, one).text;
        format!("{text}: {}", render(&linked, one.outcome()))
    });
    let mut rows: Vec<String> = rows.collect();
    // The name in the import and the name in the use have one answer.
    rows.dedup();
    (rows, linked.losses().to_vec())
}

fn render(linked: &LinkedFacts<'_>, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Resolved(Target::Module(f)) => {
            format!("module {}", linked.inventory().file(*f).path())
        }
        Outcome::Resolved(Target::Outside(o)) => {
            let package = o
                .package()
                .map_or(String::new(), |(n, v)| format!(" of {n} {v}"));
            let listed = match o.listing() {
                Listing::Listed => "library",
                Listing::Unlisted => "outside",
            };
            format!("{listed} {}{package}", o.path().join("/"))
        }
        Outcome::Unresolved(reason) => reason.code().to_owned(),
        other => format!("{other:?}"),
    }
}

/// A source file that imports each path and uses it: the first as `m0`, and so on.
fn uses(paths: &[&str]) -> String {
    let lines = paths.iter().enumerate();
    lines
        .map(|(i, path)| format!("m{i} = \"{path}\"\nm{i}()\n"))
        .collect()
}

#[test]
fn a_prefix_names_the_folder_of_its_manifest() {
    let main = uses(&[
        "ex.com/a",
        "ex.com/a/pkg",
        "ex.com/a/pkg/file",
        "ex.com/a/none",
        "ex.com/ab",
        "ex.com/a/std",
    ]);
    let files = [
        ("go.mod", "module ex.com/a\n"),
        ("main.py", main.as_str()),
        ("pkg/file.py", ""),
        ("std/x.py", ""),
    ];
    let (rows, losses) = answers(load("[\"{path}.py\"]"), &files, "main.py");
    assert_eq!(
        rows,
        [
            "m0: module main.py",
            "m1: module pkg/file.py",
            "m2: module pkg/file.py",
            "m3: module-not-found",
            "m4: outside ex.com/ab",
            "m5: module std/x.py",
        ]
    );
    assert_eq!(losses, []);
}

#[test]
fn a_path_of_a_folder_pack_needs_no_template() {
    let main = uses(&["ex.com/a/pkg", "ex.com/a/pkg/file", "std/pkg"]);
    let files = [
        ("go.mod", "module ex.com/a\n"),
        ("main.py", main.as_str()),
        ("pkg/file.py", ""),
    ];
    let (rows, _) = answers(load("[]"), &files, "main.py");
    assert_eq!(
        rows,
        [
            "m0: module pkg/file.py",
            "m1: module-not-found",
            "m2: library std/pkg",
        ]
    );
}

#[test]
fn the_longest_prefix_wins_and_a_manifest_keeps_its_folders() {
    let main = uses(&[
        "ex.com/a/tool/x",
        "ex.com/a/nested/x",
        "other.com/n/x",
        "ex.com/a/pkg",
    ]);
    let files = [
        ("go.mod", "module ex.com/a\n"),
        ("sub/go.mod", "module ex.com/a/tool\n"),
        ("nested/go.mod", "module other.com/n\n"),
        ("main.py", main.as_str()),
        ("tool/x.py", ""),
        ("sub/x.py", ""),
        ("nested/x.py", ""),
        ("pkg/p.py", ""),
    ];
    let (rows, _) = answers(load("[\"{path}.py\"]"), &files, "main.py");
    assert_eq!(
        rows,
        [
            "m0: module sub/x.py",
            "m1: module-not-found",
            "m2: module nested/x.py",
            "m3: module pkg/p.py",
        ]
    );
}

#[test]
fn two_folders_with_one_prefix_give_the_one_that_holds_the_file() {
    let inside = uses(&["ex.com/a/x"]);
    let outside = uses(&["ex.com/a/x"]);
    let files = [
        ("one/go.mod", "module ex.com/a\n"),
        ("two/go.mod", "module ex.com/a\n"),
        ("one/main.py", inside.as_str()),
        ("main.py", outside.as_str()),
        ("one/x.py", ""),
        ("two/x.py", ""),
    ];
    let pack = load("[\"{path}.py\"]");
    let (rows, _) = answers(Arc::clone(&pack), &files, "one/main.py");
    assert_eq!(rows, ["m0: module one/x.py"]);
    let (rows, _) = answers(pack, &files, "main.py");
    assert_eq!(rows, ["m0: module-not-found"]);
}

#[test]
fn an_outside_path_has_the_package_of_the_longest_requirement_of_the_nearest_manifest() {
    let manifest = "module ex.com/a
go 1.22
require dep.org/x v1.0.0
require (
\tdep.org/x/more v2.3.4 // indirect
\t\"quoted.org/q\" v0.1.0
)
";
    let main = uses(&[
        "dep.org/x",
        "dep.org/x/pkg",
        "dep.org/x/more/pkg",
        "dep.org/xy",
        "quoted.org/q",
        "std/dep",
    ]);
    let files = [
        ("go.mod", manifest),
        ("main.py", main.as_str()),
        ("sub/go.mod", "module ex.com/s\nrequire dep.org/x v9.0.0\n"),
        ("sub/s.py", main.as_str()),
    ];
    let pack = load("[]");
    let (rows, _) = answers(Arc::clone(&pack), &files, "main.py");
    assert_eq!(
        rows,
        [
            "m0: outside dep.org/x of dep.org/x v1.0.0",
            "m1: outside dep.org/x/pkg of dep.org/x v1.0.0",
            "m2: outside dep.org/x/more/pkg of dep.org/x/more v2.3.4",
            "m3: outside dep.org/xy",
            "m4: outside quoted.org/q of quoted.org/q v0.1.0",
            "m5: library std/dep",
        ]
    );
    let (rows, _) = answers(pack, &files, "sub/s.py");
    assert_eq!(rows[1], "m1: outside dep.org/x/pkg of dep.org/x v9.0.0");
    assert_eq!(rows[4], "m4: outside quoted.org/q");
}

#[test]
fn without_a_manifest_a_path_is_outside_and_has_no_package() {
    let main = uses(&["ex.com/a/pkg", "pkg"]);
    let files = [("main.py", main.as_str()), ("pkg/p.py", "")];
    let (rows, losses) = answers(load("[]"), &files, "main.py");
    assert_eq!(rows, ["m0: outside ex.com/a/pkg", "m1: module-not-found"]);
    assert_eq!(losses, []);
}

#[test]
fn a_manifest_that_does_not_parse_is_one_loss() {
    let main = uses(&["ex.com/a/pkg"]);
    let files = [
        ("go.mod", "module ex.com/a\nrequire (\n"),
        ("main.py", main.as_str()),
        ("pkg/p.py", ""),
    ];
    let (rows, losses) = answers(load("[]"), &files, "main.py");
    // The prefix is lost with the manifest, so the path is not known to lie outside.
    assert_eq!(rows, ["m0: module-not-found"]);
    let manifest = ProjectRelativePath::new("go.mod").expect("a project path");
    assert_eq!(losses, [InputLoss::at(manifest, LossReason::ManifestError)]);
}

#[test]
fn a_pack_without_templates_needs_folders_as_units() {
    let mut source = source(table("[]", GOMOD), MANIFEST);
    source.table = source.table.replace("[unit]\nof = \"folder\"\n", "");
    let error = Pack::load(&source, &grammars())
        .err()
        .expect("the pack must not load");
    assert!(error.to_string().contains("templates is empty"), "{error}");
}

fn refused(manifest: &str, query: &str) -> PackError {
    let source = source(table("[]", manifest), query);
    Pack::load(&source, &grammars())
        .err()
        .expect("the pack must not load")
}

#[test]
fn a_reader_of_a_manifest_that_the_engine_cannot_use_fails_the_load() {
    let error = refused("grammar = \"gomod\"", MANIFEST);
    assert!(matches!(error, PackError::Value(_)), "{error}");

    let error = refused("grammar = \"ini\"\nquery = \"manifest.scm\"", MANIFEST);
    assert!(matches!(error, PackError::UnknownGrammar(_)), "{error}");

    let error = refused("grammar = \"gomod\"\nquery = \"other.scm\"", MANIFEST);
    assert!(matches!(error, PackError::MissingQuery(_)), "{error}");

    let twice = "(module_directive (module_path) @module)
(require_spec (module_path) @module.name)";
    let error = refused(GOMOD, twice);
    assert!(error.to_string().contains("a list in another"), "{error}");

    let deep = "(require_spec (module_path) @a.b.c)";
    let error = refused(GOMOD, deep);
    assert!(error.to_string().contains("two dots"), "{error}");
}

/// A repository of several modules requires a module that it holds itself.
#[test]
fn a_prefix_of_the_project_wins_over_a_requirement() {
    let main = uses(&["far.com/dep"]);
    let files = [
        ("go.mod", "module ex.com/a\nrequire far.com/dep v1.0.0\n"),
        ("main.py", main.as_str()),
        ("dep/go.mod", "module far.com/dep\n"),
        ("dep/x.py", ""),
    ];
    let (rows, _) = answers(load("[]"), &files, "main.py");
    assert_eq!(rows, ["m0: module dep/x.py"]);
}
