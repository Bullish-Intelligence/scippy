//! The symbols of a pack whose top-level names are shared by the files of a folder, with members
//! that stand outside their type: what the facts, SCIP and the identity store make of them.

use std::cell::Cell;

use protobuf::Message;
use scip::types::{Index, SymbolRole};
use scippy_core::{
    DataPack, IndexRequest, LanguagePack, PreparedWorkspace, analyze as run_analysis,
};
use scippy_engine::{Grammar, Grammars, Pack, PackSource};
use scippy_model::{EdgeKind, Entity, EntityId, Snapshot, Target};
use scippy_store::{BindOptions, FixedIds, IdentityStore};

use crate::pack::project;

const TABLE: &str = r#"[pack]
id = "units"
name = "Units"
grammar = "go"
extensions = [".go"]
queries = ["all.scm"]

[namespaces]
split_types = true

[types]
class_order = "breadth"

[unit]
of = "folder"
not_imported = ["main", "*_test"]

[paths]
separator = "/"
climb = "~"
templates = []
steps = ["roots"]

[[paths.manifests]]
file = "mod.toml"
prefix = "module"

[symbols]
module = "folder"
"#;

const QUERIES: &str = r#"
(package_clause (package_identifier) @unit.name)
(function_declaration name: (identifier) @name body: (_) @body) @definition.function
((method_declaration
  receiver: (parameter_list (parameter_declaration
    type: [(type_identifier) @member-of (pointer_type (type_identifier) @member-of)]))
  name: (field_identifier) @name body: (_) @body) @definition.function
  (#set! definition.namespace "field"))
((type_spec name: (type_identifier) @name type: (struct_type) @body) @definition.class
  (#set! definition.namespace "any"))
(field_declaration name: (field_identifier) @name type: (_) @type) @definition.field
((field_declaration !name type: (type_identifier) @name @type) @definition.field
  (#set! definition.also-reference "true"))
(type_spec name: (type_identifier) @name type: (struct_type (field_declaration_list
  (field_declaration !name type: (type_identifier) @base)))) @definition.class
(parameter_declaration name: (identifier) @name @definition.parameter type: (_) @type)
(short_var_declaration left: (expression_list (identifier) @name @definition.variable))
(identifier) @reference
(type_identifier) @reference.type
((function_declaration) @scope (#set! scope.in-order "true") (#set! scope.hides-locals "true"))
((method_declaration) @scope (#set! scope.in-order "true") (#set! scope.hides-locals "true"))
(type_spec) @scope
"#;

fn pack() -> DataPack {
    let source = PackSource {
        table: TABLE.to_owned(),
        queries: vec![("all.scm".to_owned(), QUERIES.to_owned())],
        builtin_classes: None,
    };
    let grammars = Grammars::new().with("go", Grammar::new(tree_sitter_go::LANGUAGE));
    DataPack::new(Pack::load(&source, &grammars).expect("the pack loads"))
}

/// A method with a body that is long enough to bind by its digest.
fn method(of: &str, name: &str) -> String {
    format!(
        "func (s *{of}) {name}(v int) int {{\n\ttotal := v * 2\n\ttotal = total + s.n\n\treturn total\n}}\n"
    )
}

fn file(unit: &str, text: &str) -> String {
    format!("package {unit}\n\n{text}")
}

const STACK: &str = "type Stack struct {\n\tn int\n}\n";

/// A project with a `mod.toml` and these files.
struct World {
    dir: tempfile::TempDir,
    request: IndexRequest,
    ids: FixedIds,
    runs: Cell<u32>,
}

impl World {
    fn new(files: &[(&str, &str)]) -> Self {
        let (dir, request) = project(&[("mod.toml", "module = \"ex.com/m\"\n")]);
        let world = Self {
            dir,
            request,
            ids: FixedIds::default(),
            runs: Cell::new(0),
        };
        for (path, text) in files {
            world.write(path, text);
        }
        world
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.request.root.join(path);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, text).expect("a file");
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.request.root.join(path)).expect("a file");
    }

    fn index(&self) -> (Snapshot, Index) {
        let pack = pack();
        let notes = scippy_notes::NotesPack;
        let packs: [&dyn LanguagePack; 2] = [&pack, &notes];
        let result = PreparedWorkspace::new(&self.request, &packs)
            .and_then(|workspace| run_analysis(&workspace))
            .expect("the run works");
        let bytes = result.scip_bytes().expect("the SCIP index");
        let index = Index::parse_from_bytes(bytes).expect("SCIP parses");
        (result.snapshot().clone(), index)
    }

    fn store(&self) -> IdentityStore {
        IdentityStore::open(self.dir.path().join("identity.db")).expect("a store")
    }

    /// Index, and bind the facts to the identity store.
    fn publish(&self) {
        let (snapshot, _) = self.index();
        let run = self.runs.replace(self.runs.get() + 1);
        let options = BindOptions::new(format!("run {run}"));
        self.store()
            .bind(&snapshot, &options, &self.ids)
            .expect("the facts bind");
    }

    /// Annotate the entity at `locator`. The text of the annotation is the locator.
    fn annotate(&self, locator: &str) {
        self.store()
            .add(&self.ids, locator, locator, None, None)
            .unwrap_or_else(|e| panic!("cannot annotate {locator}: {e}"));
    }

    /// Where the annotation with this text is now: the state, the path, and the symbol.
    fn place(&self, text: &str) -> String {
        let store = self.store();
        let all = store.list(&Default::default()).expect("the annotations");
        let found = all.iter().find(|a| a.annotation.body == text);
        let id = &found.expect("the annotation").annotation.entity_id;
        let detail = store.detail(id).expect("the entity");
        let locator = detail.locator().expect("a locator");
        let symbol = locator.symbol.as_deref().unwrap_or_default();
        let symbol = symbol.rsplit_once(" . ").map_or(symbol, |(_, rest)| rest);
        format!("{} {} {symbol}", detail.state().as_str(), locator.path)
    }
}

/// The one entity whose symbol ends with `tail`.
fn entity<'s>(snapshot: &'s Snapshot, tail: &str) -> (EntityId, &'s Entity) {
    let all = (0..).map(EntityId).zip(&snapshot.entities);
    let found: Vec<_> = all.filter(|(_, e)| e.symbol.ends_with(tail)).collect();
    let symbols: Vec<&str> = snapshot.entities.iter().map(|e| &*e.symbol).collect();
    assert_eq!(found.len(), 1, "{tail}: {symbols:#?}");
    found[0]
}

/// The files that hold a site of the entity, with the text of the name of each.
fn sites(world: &World, snapshot: &Snapshot, id: EntityId) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for file in &snapshot.files {
        let text = std::fs::read_to_string(world.request.root.join(file.path.as_str()));
        let text = text.expect("the file");
        for site in file.sites.iter().filter(|s| s.entity == id) {
            let name = &text[site.name.start as usize..site.name.end as usize];
            out.push((file.path.as_str().to_owned(), name.to_owned()));
        }
    }
    out
}

fn at(files: &[&str], name: &str) -> Vec<(String, String)> {
    files
        .iter()
        .map(|f| ((*f).to_owned(), name.to_owned()))
        .collect()
}

#[test]
fn a_unit_is_one_module_and_another_unit_of_the_folder_is_apart() {
    let world = World::new(&[
        ("s/a.go", &file("s", STACK)),
        ("s/b.go", &file("s", &method("Stack", "Push"))),
        ("s/a_test.go", &file("s_test", "func Push() {}\n")),
        ("s/gen.go", &file("main", "func Stack() {}\n")),
    ]);
    let (snapshot, _) = world.index();

    let (module, found) = entity(&snapshot, " `ex.com/m/s`/");
    assert_eq!(found.name, "s");
    assert_eq!(
        sites(&world, &snapshot, module),
        at(&["s/a.go", "s/b.go"], "s")
    );
    for (tail, name, files) in [
        ("`ex.com/m/s`/s_test/", "s_test", &["s/a_test.go"]),
        ("`ex.com/m/s`/main/", "main", &["s/gen.go"]),
    ] {
        let (id, found) = entity(&snapshot, tail);
        assert_eq!(found.name, name);
        assert_eq!(sites(&world, &snapshot, id), at(files, name));
    }
    entity(&snapshot, "`ex.com/m/s`/s_test/Push().");
    entity(&snapshot, "`ex.com/m/s`/main/Stack().");
}

#[test]
fn a_method_is_in_its_type_also_in_another_file() {
    let world = World::new(&[
        ("s/a.go", &file("s", STACK)),
        ("s/b.go", &file("s", &method("Stack", "Push"))),
    ]);
    let (snapshot, _) = world.index();

    let (class, _) = entity(&snapshot, "`ex.com/m/s`/Stack#");
    let (_, push) = entity(&snapshot, "`ex.com/m/s`/Stack#Push().");
    assert_eq!(push.kind.label.as_ref().map(|l| l.as_str()), Some("Method"));
    let record = push.declaration.as_ref().expect("a record");
    assert_eq!(record.container, ["Stack"]);
    // The parameter is inside the method, so inside the type. It is a local symbol of its file.
    let v = snapshot.entities.iter().find(|e| e.name == "v");
    let v = v.expect("the parameter");
    let record = v.declaration.as_ref().expect("a record");
    assert_eq!(record.container, ["Stack", "Push"]);
    assert_eq!(record.parent.as_deref(), Some(&*push.symbol));
    // The receiver names the type of the other file.
    let b = snapshot.files.iter().find(|f| f.path.as_str() == "s/b.go");
    let targets = b.expect("the file").references.iter();
    let mut targets = targets.filter_map(|r| r.outcome.target().copied());
    assert!(targets.any(|t| t == Target::Entity(class)));
}

#[test]
fn a_method_overrides_the_one_of_an_embedded_type_in_a_later_file() {
    let world = World::new(&[
        ("s/a.go", &file("s", &method("Outer", "Get"))),
        (
            "s/b.go",
            &file(
                "s",
                &format!(
                    "type Outer struct {{\n\tInner\n}}\ntype Inner struct {{\n\tn int\n}}\n{}",
                    method("Inner", "Get")
                ),
            ),
        ),
    ]);
    let (snapshot, _) = world.index();
    let (outer, _) = entity(&snapshot, "Outer#Get().");
    let (inner, _) = entity(&snapshot, "Inner#Get().");
    let overrides: Vec<_> = snapshot
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Override)
        .map(|e| (e.from, e.to.target().copied()))
        .collect();
    assert_eq!(
        overrides,
        [(Some(Target::Entity(outer)), Some(Target::Entity(inner)))]
    );
}

#[test]
fn declarations_of_one_name_in_two_files_of_a_unit_are_one_symbol_with_two_definitions() {
    let world = World::new(&[
        ("s/a.go", &file("s", "func open(p int) {}\n")),
        ("s/b.go", &file("s", "func open(p int) {}\n")),
    ]);
    let (snapshot, index) = world.index();
    let (open, found) = entity(&snapshot, "`ex.com/m/s`/open().");
    assert_eq!(
        sites(&world, &snapshot, open),
        at(&["s/a.go", "s/b.go"], "open")
    );

    let definitions = |symbol: &str| {
        let occurrences = index.documents.iter().flat_map(|d| &d.occurrences);
        occurrences
            .filter(|o| o.symbol == symbol)
            .filter(|o| o.symbol_roles == SymbolRole::Definition as i32)
            .count()
    };
    assert_eq!(definitions(&found.symbol), 2);
    let (_, module) = entity(&snapshot, " `ex.com/m/s`/");
    assert_eq!(definitions(&module.symbol), 2);
    let listed = index.documents.iter().flat_map(|d| &d.symbols);
    assert_eq!(listed.filter(|s| s.symbol == found.symbol).count(), 1);
}

#[test]
fn a_method_that_moves_to_another_file_of_its_unit_keeps_its_annotation() {
    let push = method("Stack", "Push");
    let world = World::new(&[("s/a.go", &file("s", STACK)), ("s/b.go", &file("s", &push))]);
    world.publish();
    world.annotate("s/b.go::Stack.Push");
    world.write("s/a.go", &file("s", &format!("{STACK}{push}")));
    world.write("s/b.go", &file("s", ""));
    world.publish();
    assert_eq!(
        world.place("s/b.go::Stack.Push"),
        "matched s/a.go `ex.com/m/s`/Stack#Push()."
    );
}

#[test]
fn a_renamed_method_keeps_its_annotation() {
    let world = World::new(&[
        ("s/a.go", &file("s", STACK)),
        ("s/b.go", &file("s", &method("Stack", "Push"))),
    ]);
    world.publish();
    world.annotate("s/b.go::Stack.Push");
    world.write("s/b.go", &file("s", &method("Stack", "Add")));
    world.publish();
    assert_eq!(
        world.place("s/b.go::Stack.Push"),
        "moved s/b.go `ex.com/m/s`/Stack#Add()."
    );
}

#[test]
fn a_new_variant_of_a_declaration_in_an_earlier_file_keeps_the_annotation() {
    let world = World::new(&[
        ("s/a.go", &file("s", STACK)),
        ("s/c.go", &file("s", &method("Stack", "Push"))),
    ]);
    world.publish();
    world.annotate("s/c.go::Stack.Push");
    world.annotate("s/a.go::");
    let other = method("Stack", "Push").replace("v * 2", "v * 3");
    world.write("s/b.go", &file("s", &other));
    world.write("s/0.go", &file("s", ""));
    world.publish();
    assert_eq!(
        world.place("s/c.go::Stack.Push"),
        "matched s/b.go `ex.com/m/s`/Stack#Push()."
    );
    assert_eq!(world.place("s/a.go::"), "matched s/0.go `ex.com/m/s`/");
}

#[test]
fn the_module_of_a_unit_stays_when_its_first_file_goes() {
    let world = World::new(&[("s/a.go", &file("s", STACK)), ("s/b.go", &file("s", ""))]);
    world.publish();
    world.annotate("s/a.go::");
    world.remove("s/a.go");
    world.publish();
    assert_eq!(world.place("s/a.go::"), "matched s/b.go `ex.com/m/s`/");
}

#[test]
fn the_annotation_of_a_method_follows_a_rename_of_its_type() {
    let world = World::new(&[
        ("s/a.go", &file("s", STACK)),
        ("s/b.go", &file("s", &method("Stack", "Push"))),
    ]);
    world.publish();
    world.annotate("s/b.go::Stack.Push");
    world.write("s/a.go", &file("s", &STACK.replace("Stack", "Pile")));
    world.write("s/b.go", &file("s", &method("Pile", "Push")));
    world.publish();
    assert_eq!(
        world.place("s/b.go::Stack.Push"),
        "moved s/b.go `ex.com/m/s`/Pile#Push()."
    );
}

/// The files of one copy of a module at `dir`.
fn copy(dir: &str, unit: &str) -> [(String, String); 2] {
    [
        (
            format!("{dir}/go.go"),
            file(unit, &format!("{STACK}{}", method("Stack", "Push"))),
        ),
        (
            format!("{dir}/mod.toml"),
            "module = \"example\"\n".to_owned(),
        ),
    ]
}

fn world_of(files: &[(String, String)]) -> World {
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (&**p, &**t)).collect();
    World::new(&files)
}

#[test]
fn folders_with_one_module_path_have_their_own_symbols() {
    let mut files = Vec::new();
    files.extend(copy("z", "main"));
    files.extend(copy("a/b", "main"));
    files.extend(copy("y", "lib"));
    // A unit that is apart in a folder that is a copy.
    files.push(("z/t.go".to_owned(), file("z_test", "func Push() {}\n")));
    files.push(("y/t.go".to_owned(), file("main", "func Stack() {}\n")));
    let world = world_of(&files);
    let (snapshot, _) = world.index();
    // Every copy is apart, so a symbol never passes from one folder to another.
    entity(&snapshot, " example/`./y`/Stack#Push().");
    entity(&snapshot, " example/`./y`/main/Stack().");
    entity(&snapshot, " example/`./z`/main/Stack#Push().");
    entity(&snapshot, " example/`./z`/z_test/Push().");
    entity(&snapshot, " example/`./a/b`/Stack#Push().");
    assert!(
        snapshot
            .diagnostics
            .iter()
            .all(|d| d.code != "symbol-shared")
    );
}

#[test]
fn a_unit_apart_at_a_root_without_a_manifest_is_not_the_folder_of_its_name() {
    let world = World::new(&[
        ("a.go", &file("x", "func F() {}\n")),
        ("a_test.go", &file("x_test", "func F() {}\n")),
        ("x_test/b.go", &file("x_test", "func F() {}\n")),
    ]);
    std::fs::remove_file(world.request.root.join("mod.toml")).expect("the manifest");
    let (snapshot, _) = world.index();
    entity(&snapshot, " . F().");
    entity(&snapshot, " `.`/x_test/F().");
    entity(&snapshot, " x_test/F().");
}

/// Index these files of one folder. The run must work, without the warning for a symbol of two
/// units.
fn indexes(files: &[(&str, &str)]) -> Snapshot {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(p, t)| (format!("s/{p}"), file("s", t)))
        .collect();
    let (snapshot, _) = world_of(&files).index();
    let shared = snapshot
        .diagnostics
        .iter()
        .any(|d| d.code == "symbol-shared");
    assert!(!shared, "{:?}", snapshot.diagnostics);
    snapshot
}

#[test]
fn a_type_and_a_function_of_one_name_index() {
    indexes(&[("a.go", STACK), ("b.go", "func Stack() {}\n")]);
}

#[test]
fn a_field_and_a_method_of_one_name_through_an_alias_index() {
    indexes(&[
        ("a.go", "type S struct {\n\tn int\n}\ntype A = S\n"),
        ("b.go", "func (a A) n() {}\nfunc (s S) n() {}\n"),
        ("c.go", "func (a A) n() {}\n"),
    ]);
}

#[test]
fn many_init_functions_and_blank_names_of_a_unit_are_one_entity_each() {
    let text = "func init() {}\nfunc init() {}\nfunc _() {}\nvar _ = 1\nvar _ = 2\n";
    let snapshot = indexes(&[("a.go", text), ("b.go", text)]);
    entity(&snapshot, "`ex.com/m/s`/init().");
}

#[test]
fn local_types_of_one_name_and_their_methods_index() {
    let text = "func f() {\n\ttype T struct{ n int }\n\t{\n\t\ttype T struct{ m int }\n\t}\n}\n\
                func g() {\n\ttype T struct{ n int }\n}\nfunc (t T) M() {}\n";
    let other = "func h() {\n\ttype T struct{ n int }\n}\nfunc (t T) M() {}\n";
    indexes(&[("a.go", text), ("b.go", other)]);
}

#[test]
fn half_written_files_index() {
    for text in [
        "func () {}\n",
        "func (s *) M() {}\n",
        "type struct {\n",
        "type T struct {\n\t*\n}\n",
        "var = 1\n",
        "func (s *Stack) () {}\ntype Stack struct{}\n",
        "func f( {\n",
        "package\n",
    ] {
        let world = World::new(&[("s/a.go", &file("s", text)), ("s/b.go", text)]);
        world.index();
        world.publish();
    }
}

#[test]
fn a_link_by_type_and_method_finds_a_method_outside_its_type() {
    let world = World::new(&[
        ("s/a.go", &file("s", STACK)),
        ("s/b.go", &file("s", &method("Stack", "Push"))),
        ("note.md", "See `s/b.go::Stack.Push`.\n"),
    ]);
    let (snapshot, _) = world.index();
    let (push, _) = entity(&snapshot, "Stack#Push().");
    let links: Vec<_> = snapshot
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Link)
        .map(|e| e.to.target().copied())
        .collect();
    assert_eq!(links, [Some(Target::Entity(push))]);
}

#[test]
fn a_copy_of_a_module_does_not_take_the_annotations_of_the_original() {
    let world = world_of(&copy("z", "lib"));
    world.publish();
    world.annotate("z/go.go::Stack.Push");
    world.annotate("z/go.go::");
    for (path, text) in copy("a", "lib") {
        world.write(&path, &text);
    }
    world.publish();
    assert_eq!(
        world.place("z/go.go::Stack.Push"),
        "moved z/go.go example/`./z`/Stack#Push()."
    );
    assert_eq!(world.place("z/go.go::"), "moved z/go.go example/`./z`/");
}

#[test]
fn a_copy_that_goes_does_not_give_its_annotations_to_the_one_that_stays() {
    // The copies are there from the start, or the one that goes was there first. The file of the
    // copy that stays can get another name in the same step.
    for (first, renamed) in [
        (&["a", "z"][..], false),
        (&["a"], false),
        (&["a", "z"], true),
        (&["a"], true),
    ] {
        let files: Vec<(String, String)> = first.iter().flat_map(|d| copy(d, "lib")).collect();
        let world = world_of(&files);
        world.publish();
        world.annotate("a/go.go::Stack.Push");
        world.annotate("a/go.go::");
        for (path, text) in copy("z", "lib") {
            world.write(&path, &text);
        }
        world.publish();
        world.annotate("z/go.go::Stack.Push");
        world.annotate("z/go.go::");
        world.remove("a/go.go");
        world.remove("a/mod.toml");
        if renamed {
            world.remove("z/go.go");
            world.write("z/main.go", &copy("z", "lib")[0].1);
        }
        world.publish();
        for note in ["z/go.go::Stack.Push", "z/go.go::"] {
            let now = world.place(note);
            let stayed = if renamed {
                let review = now.starts_with("ambiguous") || now.starts_with("orphaned");
                review || now.contains(" z/main.go example/")
            } else {
                now.contains(" z/go.go example/") && !now.starts_with("ambiguous")
            };
            assert!(stayed, "{first:?} {renamed} {note}: {now}");
        }
        for note in ["a/go.go::Stack.Push", "a/go.go::"] {
            let now = world.place(note);
            let review = now.starts_with("ambiguous") || now.starts_with("orphaned");
            assert!(review, "{first:?} {renamed} {note}: {now}");
        }
    }
}

#[test]
fn a_twin_at_the_root_is_not_a_unit_that_is_apart() {
    let world = World::new(&[
        ("a.go", &file("x", "func F() {}\n")),
        ("a_test.go", &file("x_test", "func F() {}\n")),
        ("v/mod.toml", "module = \"ex.com/m\"\n"),
        ("v/a.go", &file("x", "func F() {}\n")),
    ]);
    let (snapshot, _) = world.index();
    entity(&snapshot, "`ex.com/m`/`./.`/F().");
    entity(&snapshot, "`ex.com/m`/`./.`/x_test/F().");
    entity(&snapshot, "`ex.com/m`/`./v`/F().");
}

#[test]
fn a_file_without_a_unit_name_changes_no_symbol_of_the_others() {
    for other in ["", "func F() {\n"] {
        let world = World::new(&[
            ("s/b.go", &file("s", STACK)),
            ("t/b_test.go", &file("t_test", "func G() {}\n")),
        ]);
        let symbols = || {
            let entities = world.index().0.entities;
            let named = entities.into_iter().filter(|e| !e.symbol.contains("a.go"));
            let mut symbols: Vec<String> = named.map(|e| e.symbol).collect();
            symbols.sort();
            symbols
        };
        let before = symbols();
        world.publish();
        world.annotate("s/b.go::");
        world.write("s/a.go", other);
        world.write("t/a.go", other);
        let after = symbols();
        assert!(before.iter().all(|s| after.contains(s)), "{after:#?}");
        world.publish();
        assert_eq!(world.place("s/b.go::"), "matched s/b.go `ex.com/m/s`/");
    }
}

#[test]
fn the_module_annotation_of_a_unit_does_not_go_to_another_unit() {
    // The first file of the main unit comes to a folder with tests only.
    let world = World::new(&[("s/a_test.go", &file("s_test", "func F() {}\n"))]);
    world.publish();
    world.annotate("s/a_test.go::");
    world.write("s/a.go", &file("s", STACK));
    world.publish();
    assert_eq!(
        world.place("s/a_test.go::"),
        "moved s/a_test.go `ex.com/m/s`/s_test/"
    );
    // Another unit gets more files and becomes the main one.
    let world = World::new(&[
        ("s/a.go", &file("x", "func F() {}\n")),
        ("s/b.go", &file("y", "func G() {}\n")),
    ]);
    world.publish();
    world.annotate("s/a.go::");
    world.annotate("s/b.go::");
    world.write("s/c.go", &file("y", ""));
    world.publish();
    assert_eq!(world.place("s/a.go::"), "moved s/a.go `ex.com/m/s`/x/");
    assert_eq!(world.place("s/b.go::"), "moved s/b.go `ex.com/m/s`/");
}

#[test]
fn a_new_package_clause_keeps_the_annotations() {
    let push = method("Stack", "Push");
    let world = World::new(&[("s/a.go", &file("x", STACK)), ("s/b.go", &file("x", &push))]);
    world.publish();
    world.annotate("s/a.go::");
    world.annotate("s/b.go::Stack.Push");
    world.write("s/a.go", &file("y", STACK));
    world.write("s/b.go", &file("y", &push));
    world.publish();
    assert_eq!(world.place("s/a.go::"), "matched s/a.go `ex.com/m/s`/");
    assert_eq!(
        world.place("s/b.go::Stack.Push"),
        "matched s/b.go `ex.com/m/s`/Stack#Push()."
    );
    // One file leaves the unit: the module note stays with the files that did not.
    world.write("s/a.go", &file("z", STACK));
    world.publish();
    let now = world.place("s/a.go::");
    assert_eq!(now, "ambiguous s/a.go `ex.com/m/s`/");
}

#[test]
fn methods_of_types_that_are_not_found_stay_apart() {
    let text = format!(
        "{}{}func Push() {{}}\n",
        method("A", "Push"),
        method("B", "Push")
    );
    let world = World::new(&[("s/a.go", &file("s", &text))]);
    let (snapshot, _) = world.index();
    let (_, a) = entity(&snapshot, "`ex.com/m/s`/A#Push().");
    entity(&snapshot, "`ex.com/m/s`/B#Push().");
    entity(&snapshot, "`ex.com/m/s`/Push().");
    let record = a.declaration.as_ref().expect("a record");
    assert_eq!(record.container, ["A"]);
}

#[test]
fn a_method_keeps_its_symbol_when_the_file_of_its_type_goes_and_comes_back() {
    let push = method("Stack", "Push");
    let world = World::new(&[("s/a.go", &file("s", STACK)), ("s/b.go", &file("s", &push))]);
    world.publish();
    world.annotate("s/b.go::Stack.Push");
    world.remove("s/a.go");
    world.write("s/0.go", &file("s", "func Push() {}\n"));
    world.publish();
    let want = "matched s/b.go `ex.com/m/s`/Stack#Push().";
    assert_eq!(world.place("s/b.go::Stack.Push"), want);
    world.write("s/a.go", &file("s", STACK));
    world.publish();
    assert_eq!(world.place("s/b.go::Stack.Push"), want);
}

/// The digests of `open` in a unit with these two files.
fn digests_of_open(files: [(&str, &str); 2]) -> scippy_model::Digests {
    let world = world_of(&files.map(|(p, t)| (p.to_owned(), file("s", t))));
    let (snapshot, _) = world.index();
    let (_, open) = entity(&snapshot, "`ex.com/m/s`/open().");
    open.digests.clone().expect("digests")
}

#[test]
fn a_change_in_any_file_of_a_unit_changes_the_digests_of_a_shared_declaration() {
    let one = "func open() { a := 1; _ = a }\n";
    let two = "func open() { b := 2; _ = b }\n";
    let edited = "func open(x int) { b := 3; _ = b + x }\n";
    let before = digests_of_open([("s/a.go", one), ("s/b.go", two)]);
    assert_ne!(
        before,
        digests_of_open([("s/a.go", one), ("s/b.go", edited)])
    );
    // The names of the files do not count.
    assert_eq!(before, digests_of_open([("s/c.go", one), ("s/b.go", two)]));
    // Equal declarations have the digests of one.
    let alone = digests_of_open([("s/a.go", one), ("s/b.go", "")]);
    assert_eq!(alone, digests_of_open([("s/a.go", one), ("s/b.go", one)]));
}

/// A project with `Stack.Push` and `Queue.Push`, both annotated.
fn two_types(stack: &str, queue: &str) -> World {
    let types = format!("{STACK}{}", STACK.replace("Stack", "Queue"));
    let world = World::new(&[
        ("s/a.go", &file("s", &types)),
        ("s/b.go", &file("s", &format!("{stack}{queue}"))),
    ]);
    world.publish();
    world.annotate("s/b.go::Stack.Push");
    world.annotate("s/b.go::Queue.Push");
    world
}

#[test]
fn a_method_that_moves_between_types_with_a_method_of_its_name_is_never_taken_for_another() {
    let long = method("Stack", "Push");
    let other = method("Queue", "Push").replace("v * 2", "v * 7");
    let short = |of: &str, n: u8| format!("func (s *{of}) Push() int {{ return {n} }}\n");
    // Each case: the methods before, those after, and the type that has the old code of
    // `Stack.Push` and of `Queue.Push` after, when any has it.
    let cases = [
        // The body of `Stack.Push` moves to `Queue`, and the one of `Queue.Push` goes.
        (
            long.clone(),
            other.clone(),
            long.replace("Stack", "Queue"),
            Some("Queue"),
            None,
        ),
        // The two exchange their bodies.
        (
            long.clone(),
            other.clone(),
            format!(
                "{}{}",
                long.replace("Stack", "Queue"),
                other.replace("Queue", "Stack")
            ),
            Some("Queue"),
            Some("Stack"),
        ),
        (
            short("Stack", 1),
            short("Queue", 2),
            format!("{}{}", short("Queue", 1), short("Stack", 2)),
            Some("Queue"),
            Some("Stack"),
        ),
        (
            short("Stack", 1),
            short("Queue", 2),
            short("Queue", 1),
            Some("Queue"),
            None,
        ),
    ];
    for (stack, queue, after, stack_at, queue_at) in cases {
        let world = two_types(&stack, &queue);
        world.write("s/b.go", &file("s", &after));
        world.publish();
        for (note, at) in [
            ("s/b.go::Stack.Push", stack_at),
            ("s/b.go::Queue.Push", queue_at),
        ] {
            let now = world.place(note);
            let review = now.starts_with("ambiguous") || now.starts_with("orphaned");
            let right = at.is_some_and(|t| now.ends_with(&format!("{t}#Push().")));
            // An edit in place keeps the annotation, when the old code is nowhere.
            let own = note
                .trim_start_matches("s/b.go::")
                .replace(".Push", "#Push().");
            let edited = at.is_none() && now.ends_with(&own);
            assert!(review || right || edited, "{after}\n{note}: {now}");
        }
    }
}

#[test]
fn a_type_that_takes_the_name_of_a_renamed_one_does_not_take_its_annotations() {
    let stack = "type Stack struct {\n\titems []int\n\tsize int\n\tlimit int\n}\n";
    let fresh = "type Stack struct {\n\tname string\n\tdepth int\n\twidth int\n}\n";
    let push = method("Stack", "Push");
    let world = World::new(&[("s/a.go", &file("s", stack)), ("s/b.go", &file("s", &push))]);
    world.publish();
    world.annotate("s/a.go::Stack");
    world.annotate("s/b.go::Stack.Push");
    let pile = stack.replace("Stack", "Pile");
    world.write("s/a.go", &file("s", &format!("{pile}{fresh}")));
    let other = method("Stack", "Push").replace("v * 2", "v * 9");
    world.write(
        "s/b.go",
        &file("s", &format!("{}{other}", method("Pile", "Push"))),
    );
    world.publish();
    for (note, right) in [
        ("s/a.go::Stack", "Pile#"),
        ("s/b.go::Stack.Push", "Pile#Push()."),
    ] {
        let now = world.place(note);
        let review = now.starts_with("ambiguous") || now.starts_with("orphaned");
        assert!(review || now.ends_with(right), "{note}: {now}");
    }
}
