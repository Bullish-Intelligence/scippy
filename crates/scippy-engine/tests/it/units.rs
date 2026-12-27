//! Units: the files of a folder that share their top-level names, with a small inline pack over
//! the Python grammar. `global main` names the unit of a file, `use("a/b")` imports the folder
//! `a/b` under the name of its target, `use("a/b", x)` under the name `x`, and `star("a/b")` takes
//! every name of it.

use std::sync::Arc;

use scippy_engine::{
    Grammar, Grammars, Inventory, LinkedFacts, Outcome, Pack, PackError, PackSource, RawFile,
    Target,
};
use scippy_model::ProjectRelativePath;

const TABLE: &str = r#"
[pack]
id = "units"
name = "Units"
grammar = "python"
extensions = [".py"]
queries = ["q.scm"]

[unit]
of = "folder"
not_imported = ["main", "*_test"]

[paths]
separator = "/"
climb = "~"
templates = []
version_mark = "v"
steps = ["roots"]
implicit_roots = [""]
"#;

const QUERY: &str = r#"
(global_statement (identifier) @unit.name)
(function_definition) @scope
(function_definition name: (identifier) @name) @definition.function
(assignment left: (identifier) @name right: (_) @value) @definition.variable
(identifier) @reference
(attribute object: (_) @reference.object attribute: (identifier) @reference.member) @reference.qualified
(attribute object: (_) @expr.head attribute: (identifier) @expr.member) @expr.attr

((call function: (identifier) @_use
   arguments: (argument_list . (string (string_content) @import.module) .)) @import
 (#eq? @_use "use")
 (#set! import.name "from-target"))
((call function: (identifier) @_use
   arguments: (argument_list . (string (string_content) @import.module) . (identifier) @import.name)) @import
 (#eq? @_use "use"))
((call function: (identifier) @import.glob
   arguments: (argument_list . (string (string_content) @import.module) .)) @import
 (#eq? @import.glob "star"))
"#;

fn source(table: &str, query: &str) -> PackSource {
    PackSource {
        table: table.to_owned(),
        queries: vec![("q.scm".to_owned(), query.to_owned())],
        builtin_classes: None,
    }
}

fn load(table: &str, query: &str) -> Result<Pack, PackError> {
    let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
    Pack::load(&source(table, query), &grammars)
}

fn inventory(files: &[(&str, &str)]) -> Inventory {
    inventory_of(TABLE, files)
}

fn inventory_of(table: &str, files: &[(&str, &str)]) -> Inventory {
    let raw = files
        .iter()
        .map(|(path, text)| RawFile {
            path: ProjectRelativePath::new(path).expect("a project path"),
            bytes: text.as_bytes().to_vec(),
        })
        .collect();
    let pack = Arc::new(load(table, QUERY).expect("the pack loads"));
    Inventory::new(pack, raw).expect("no path twice")
}

/// One row for each reference: `path text -> answer`.
fn rows(inventory: &Inventory, reverse: bool) -> Vec<String> {
    let parsed = inventory.parse().expect("every file parses");
    let mut order: Vec<_> = inventory.ids().collect();
    if reverse {
        order.reverse();
    }
    let linked = LinkedFacts::link_in_order(parsed, &order, reverse);
    let path = |file| inventory.file(file).path().as_str().to_owned();
    let mut rows = Vec::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => e
                    .sites()
                    .iter()
                    .map(|s| {
                        let d = linked.declaration(*s).expect("a declaration");
                        format!("{}:{}", path(s.file()), d.name)
                    })
                    .collect::<Vec<_>>()
                    .join("+"),
                Outcome::Resolved(Target::Module(f)) => format!("module {}", path(*f)),
                Outcome::Resolved(Target::Outside(o)) => format!("outside {}", o.path().join("/")),
                Outcome::Resolved(_) => "other".to_owned(),
                Outcome::Ambiguous(_) => "ambiguous".to_owned(),
                Outcome::Unresolved(reason) => reason.code().to_owned(),
            };
            let text = linked.site(id, one).text;
            rows.push(format!("{} {text} -> {answer}", path(id)));
        }
    }
    rows
}

fn run(files: &[(&str, &str)]) -> Vec<String> {
    let inventory = inventory(files);
    let found = rows(&inventory, false);
    assert_eq!(found, rows(&inventory, true), "the order of the link");
    found
}

/// The answers for the references with this text in this file.
fn at<'r>(rows: &'r [String], path: &str, text: &str) -> Vec<&'r str> {
    let head = format!("{path} {text} -> ");
    rows.iter()
        .filter_map(|r| r.strip_prefix(head.as_str()))
        .collect()
}

#[test]
fn a_file_sees_the_names_of_its_sibling_files() {
    let rows = run(&[
        ("p/a.py", "global p\nx = helper()\ny = x\n"),
        ("p/b.py", "global p\ndef helper():\n    return y\n"),
    ]);
    assert_eq!(at(&rows, "p/a.py", "helper"), ["p/b.py:helper"]);
    assert_eq!(at(&rows, "p/a.py", "x"), ["p/a.py:x"]);
    assert_eq!(at(&rows, "p/b.py", "y"), ["p/a.py:y"]);
}

#[test]
fn a_local_name_wins_over_a_name_of_a_sibling_file() {
    let rows = run(&[
        ("p/a.py", "global p\ndef f():\n    x = 1\n    return x\n"),
        ("p/b.py", "global p\nx = 2\n"),
    ]);
    assert_eq!(at(&rows, "p/a.py", "x"), ["p/a.py:x"]);
}

#[test]
fn an_import_of_a_sibling_file_is_not_visible() {
    let rows = run(&[
        ("p/a.py", "global p\nuse(\"lib\")\ny = lib\n"),
        ("p/b.py", "global p\nz = lib\n"),
        ("lib/c.py", "global lib\n"),
    ]);
    assert_eq!(at(&rows, "p/a.py", "lib"), ["module lib/c.py"; 2]);
    assert_eq!(at(&rows, "p/b.py", "lib"), ["no-binding"]);
}

#[test]
fn a_star_import_serves_its_file_only() {
    let rows = run(&[
        ("p/a.py", "global p\nstar(\"lib\")\n"),
        ("p/b.py", "global p\ny = p\n"),
        ("q/a.py", "global q\nuse(\"p\")\nz = p.lib\n"),
        ("lib/c.py", "global lib\ndef f():\n    pass\n"),
    ]);
    assert_eq!(at(&rows, "p/b.py", "p"), ["no-binding"]);
    assert_eq!(at(&rows, "q/a.py", "lib"), ["name-not-in-module"]);
}

#[test]
fn two_units_of_one_folder_do_not_see_each_other() {
    let rows = run(&[
        ("p/a.py", "global p\nx = y\n"),
        ("p/a_test.py", "global p_test\ny = x\n"),
    ]);
    assert_eq!(at(&rows, "p/a.py", "y"), ["no-binding"]);
    assert_eq!(at(&rows, "p/a_test.py", "x"), ["no-binding"]);
}

#[test]
fn a_name_that_two_files_declare_is_one_entity() {
    let rows = run(&[
        ("p/a.py", "global p\nx = 1\n"),
        ("p/b.py", "global p\nx = 2\n"),
        ("p/c.py", "global p\ny = x\n"),
        ("q/a.py", "global q\nuse(\"p\")\nz = p.x\n"),
    ]);
    assert_eq!(at(&rows, "p/c.py", "x"), ["p/a.py:x+p/b.py:x"]);
    assert_eq!(at(&rows, "q/a.py", "x"), ["p/a.py:x+p/b.py:x"]);
}

#[test]
fn an_import_reaches_the_importable_unit_and_reads_its_members() {
    let rows = run(&[
        ("lib/a_test.py", "global lib_test\nhelper = 0\n"),
        ("lib/b.py", "global real\n"),
        ("lib/c.py", "global real\ndef helper():\n    pass\n"),
        ("lib/d.py", "global main\nother = 0\n"),
        (
            "app/a.py",
            "global main\nuse(\"lib\")\ny = real.helper\nz = real.other\n",
        ),
    ]);
    assert_eq!(at(&rows, "app/a.py", "lib"), ["module lib/b.py"]);
    assert_eq!(at(&rows, "app/a.py", "real"), ["module lib/b.py"; 2]);
    assert_eq!(at(&rows, "app/a.py", "helper"), ["lib/c.py:helper"]);
    assert_eq!(at(&rows, "app/a.py", "other"), ["name-not-in-module"]);
}

#[test]
fn a_folder_with_no_importable_unit_is_no_target() {
    let rows = run(&[
        ("tool/a.py", "global main\n"),
        ("app/a.py", "global app\nuse(\"tool\")\ny = tool\n"),
    ]);
    assert_eq!(at(&rows, "app/a.py", "tool"), ["namespace-folder"; 2]);
}

#[test]
fn an_import_name_comes_from_the_path_without_its_version() {
    let rows = run(&[(
        "app/a.py",
        "global app\nuse(\"far/away/v2\")\nuse(\"far/yaml.v3\")\nuse(\"far/x\", y)\n\
         a = away.f\nb = yaml\nc = y\nd = v2\n",
    )]);
    assert_eq!(at(&rows, "app/a.py", "away"), ["outside far/away/v2"]);
    assert_eq!(at(&rows, "app/a.py", "yaml"), ["outside far/yaml.v3"]);
    assert_eq!(at(&rows, "app/a.py", "y"), ["outside far/x"; 2]);
    assert_eq!(at(&rows, "app/a.py", "v2"), ["no-binding"]);
}

#[test]
fn the_name_of_a_unit_is_no_reference() {
    let rows = run(&[("p/a.py", "global p\n")]);
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn a_file_of_a_unit_knows_its_unit() {
    let inventory = inventory(&[
        ("p/a.py", "global p\n"),
        ("p/a_test.py", "global p_test\n"),
        ("p/b.py", "global p\n"),
        ("t/a.py", "global main\n"),
    ]);
    let linked = LinkedFacts::link(inventory.parse().expect("every file parses"));
    let views: Vec<_> = inventory
        .ids()
        .map(|id| {
            let unit = linked.unit(id).expect("a pack with units");
            let files: Vec<_> = unit
                .files
                .iter()
                .map(|f| inventory.file(*f).path().as_str())
                .collect();
            let name = unit.name.expect("a name");
            assert_eq!(linked.file(id).slice(unit.name_span.expect("a span")), name);
            (name, files, unit.main)
        })
        .collect();
    assert_eq!(
        views,
        [
            ("p", vec!["p/a.py", "p/b.py"], true),
            ("p_test", vec!["p/a_test.py"], false),
            ("p", vec!["p/a.py", "p/b.py"], true),
            ("main", vec!["t/a.py"], true),
        ]
    );
}

#[test]
fn a_pack_without_units_cannot_name_them() {
    let table = TABLE.replace(
        "[unit]\nof = \"folder\"\nnot_imported = [\"main\", \"*_test\"]\n",
        "",
    );
    let failed = load(&table, QUERY).err().expect("the pack does not load");
    assert!(failed.to_string().contains("[unit]"), "{failed}");
}

#[test]
fn a_star_import_can_bring_the_capitalized_names_only() {
    let files = [
        (
            "lib/a.py",
            "global lib\ndef Big():\n    pass\ndef small():\n    pass\n",
        ),
        (
            "app/a.py",
            "global app\nstar(\"lib\")\nx = Big\ny = small\n",
        ),
    ];
    let table = format!("{TABLE}\n[types]\ncapitalized_exports = true\n");
    let rows = rows(&inventory_of(&table, &files), false);
    assert_eq!(at(&rows, "app/a.py", "Big"), ["lib/a.py:Big"]);
    assert_eq!(at(&rows, "app/a.py", "small"), ["glob-import-in-file"]);
}
