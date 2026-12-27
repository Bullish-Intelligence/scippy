//! Members declared outside their type, and the type layer for written containers, several
//! results, and conversions. The pack here is small and reads one grammar with such a shape.

use std::sync::Arc;

use scippy_engine::{
    Grammar, Grammars, Inventory, LinkedFacts, Outcome, Pack, PackSource, RawFile, Target,
};
use scippy_model::ProjectRelativePath;

const TABLE: &str = r#"
[pack]
id = "small"
name = "Small"
grammar = "go"
extensions = [".go"]
queries = ["q.scm"]

[namespaces]
split_types = true

[names.builtins]
class = ["int", "string", "error"]
function = ["append", "len", "make"]

[types]
class_order = "breadth"
tuples = ["tuple"]
base_members = { error = [] }

[types.iterate]
map = "0"
chan = "0"

[types.index]
slice = "0"
map = "1"
chan = "0"

[types.call]
func = "0"

[unit]
of = "folder"

[paths]
separator = "/"
climb = "~"
templates = []
steps = ["roots"]
implicit_roots = [""]
"#;

const QUERY: &str = r##"
((function_declaration name: (identifier) @name body: (_) @body) @definition.function)
((method_declaration
  receiver: (parameter_list (parameter_declaration
    type: [(type_identifier) @member-of (pointer_type (type_identifier) @member-of)]))
  name: (field_identifier) @name body: (_) @body) @definition.function
  (#set! definition.namespace "field"))
((type_spec name: (type_identifier) @name type: (struct_type) @body) @definition.class
  (#set! definition.namespace "any"))
((type_spec name: (type_identifier) @name type: [(slice_type) (map_type) (function_type)] @body @type)
  @definition.class (#set! definition.namespace "any"))
(field_declaration name: (field_identifier) @name type: (_) @type) @definition.field
((field_declaration !name type: (type_identifier) @name @type) @definition.field
  (#set! definition.also-reference "true"))
(type_spec name: (type_identifier) @name type: (struct_type (field_declaration_list
  (field_declaration !name type: (type_identifier) @base)))) @definition.class

((short_var_declaration left: (expression_list (identifier) @name @definition.variable)
  right: (expression_list . (_) @value .))
  (#set! definition.redeclares "true")
  (#set! definition.element "by-position"))
(parameter_declaration name: (identifier) @name @definition.parameter type: (_) @type)
(var_spec name: (identifier) @name @definition.variable type: (_) @type)
(range_clause left: (expression_list . (identifier) @name @definition.variable) right: (_) @iter)
((range_clause left: (expression_list (identifier) . (identifier) @name @definition.variable))
  @value)
(range_clause right: (_) @expr.head) @expr.index
(function_declaration name: (identifier) @name result: (_) @returns) @definition.function
((method_declaration name: (field_identifier) @name result: (_) @returns) @definition.function
  (#set! definition.namespace "field"))

(selector_expression operand: (_) @expr.head field: (field_identifier) @expr.member) @expr.attr
(call_expression function: (_) @expr.head) @expr.call
(composite_literal type: (_) @expr.head) @expr.call
(pointer_type (_) @expr.head) @expr.wrap
(unary_expression operator: "&" operand: (_) @expr.head) @expr.wrap
(unary_expression operator: "<-" operand: (_) @expr.head) @expr.index
(parenthesized_expression (_) @expr.head) @expr.wrap
(index_expression operand: (_) @expr.head) @expr.index
((slice_type element: (_) @expr.arg) @expr.index (#set! expr.class "slice"))
((map_type key: (_) @expr.arg value: (_) @expr.arg) @expr.index (#set! expr.class "map"))
((channel_type value: (_) @expr.arg) @expr.index (#set! expr.class "chan"))
((function_type result: (_) @expr.arg) @expr.index (#set! expr.class "func"))
; A result list gives one value for each name, or for each type that has no name.
((function_declaration result: (parameter_list (parameter_declaration !name type: (_) @expr.arg))
  @expr.index) (#set! expr.class "tuple"))
((function_declaration result: (parameter_list (parameter_declaration name: (identifier) @expr.arg))
  @expr.index) (#set! expr.class "tuple"))
((method_declaration result: (parameter_list (parameter_declaration !name type: (_) @expr.arg))
  @expr.index) (#set! expr.class "tuple"))
((method_declaration result: (parameter_list (parameter_declaration name: (identifier) @expr.arg))
  @expr.index) (#set! expr.class "tuple"))
(parameter_declaration name: (identifier) @expr.cast type: (_) @expr.head)
(type_assertion_expression type: (_) @expr.head) @expr.cast
(type_conversion_expression type: (_) @expr.head) @expr.cast

(composite_literal type: (_) @reference.of
  body: (literal_value (keyed_element key: (literal_element (identifier) @reference.field))))
; A value in a literal can elide its type: it is an element of the literal around it.
(composite_literal type: (_) @expr.head body: (literal_value) @expr.wrap)
(literal_value [(literal_element (literal_value) @expr.element)
  (keyed_element (literal_element) . (literal_element (literal_value) @expr.element))
]) @expr.head
(literal_value (keyed_element . (literal_element (literal_value) @expr.key))) @expr.head
(literal_value [
  (literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))) @reference.of)
  (keyed_element (literal_element) . (literal_element (literal_value
    (keyed_element . (literal_element (identifier) @reference.field))) @reference.of))
  (keyed_element . (literal_element (literal_value
    (keyed_element . (literal_element (identifier) @reference.field))) @reference.of))])
(generic_type type: (_) @expr.head) @expr.wrap
(generic_type type: (type_identifier) @reference.any)
((labeled_statement label: (label_name) @name @definition.variable)
  (#set! definition.namespace "label"))
(continue_statement (label_name) @reference.label)

(identifier) @reference
(type_identifier) @reference.type
(selector_expression
  operand: (_) @reference.object
  field: (field_identifier) @reference.member) @reference.qualified

(package_clause (package_identifier) @unit.name)
((import_spec path: (interpreted_string_literal
  (interpreted_string_literal_content) @import.module)) @import
  (#set! import.name "from-target"))
(qualified_type package: (package_identifier) @reference)
(qualified_type package: (package_identifier) @reference.object
  name: (type_identifier) @reference.member) @reference.qualified
(qualified_type package: (package_identifier) @expr.head
  name: (type_identifier) @expr.member) @expr.attr
((field_declaration !name type: (qualified_type name: (type_identifier) @name) @type)
  @definition.field (#set! definition.also-reference "true"))
(type_spec name: (type_identifier) @name type: (struct_type (field_declaration_list
  (field_declaration !name type: (qualified_type) @base)))) @definition.class

((function_declaration) @scope (#set! scope.in-order "true") (#set! scope.hides-locals "true"))
((method_declaration) @scope (#set! scope.in-order "true") (#set! scope.hides-locals "true"))
((if_statement) @scope (#set! scope.in-order "true"))
((func_literal) @scope (#set! scope.in-order "true"))
(type_spec) @scope
"##;

fn pack(table: &str) -> Arc<Pack> {
    let source = PackSource {
        table: table.to_owned(),
        queries: vec![("q.scm".to_owned(), QUERY.to_owned())],
        builtin_classes: None,
    };
    let grammars = Grammars::new().with("go", Grammar::new(tree_sitter_go::LANGUAGE));
    Arc::new(Pack::load(&source, &grammars).expect("the pack loads"))
}

/// Run `check` on the linked facts of one file.
fn linked<T>(table: &str, code: &str, check: impl FnOnce(&LinkedFacts<'_>) -> T) -> T {
    let file = RawFile {
        path: ProjectRelativePath::new("m.go").expect("a project path"),
        bytes: code.as_bytes().to_vec(),
    };
    let inventory = Inventory::new(pack(table), vec![file]).expect("one file");
    let parsed = inventory.parse().expect("the file parses");
    check(&LinkedFacts::link(parsed))
}

/// The answer of every reference: its text, its line, and what it names. A declaration is
/// `name@line`.
struct Answers(Vec<(String, usize, String)>);

impl Answers {
    /// The answer of the reference with this text on this line.
    fn on(&self, line: usize, text: &str) -> &str {
        let found = self.0.iter().find(|r| r.0 == text && r.1 == line);
        &found
            .unwrap_or_else(|| panic!("no reference {text:?} on line {line}: {:?}", self.0))
            .2
    }

    fn has(&self, line: usize, text: &str) -> bool {
        self.0.iter().any(|r| r.0 == text && r.1 == line)
    }
}

fn line_of(code: &str, at: u32) -> usize {
    code[..at as usize].matches('\n').count() + 1
}

fn answers_with(table: &str, code: &str) -> Answers {
    linked(table, code, |facts| {
        let file = facts.inventory().ids().next().expect("one file");
        let site = |id| {
            let d = facts.declaration(id).expect("a declaration");
            format!("{}@{}", d.name, line_of(code, d.name_span.start))
        };
        let entity = |e: &scippy_engine::Entity| {
            let sites: Vec<String> = e.sites().iter().map(|s| site(*s)).collect();
            sites.join("+")
        };
        let rows = facts.references(file).iter().map(|one| {
            let at = facts.site(file, one);
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => entity(e),
                Outcome::Resolved(Target::Builtin(_)) => "builtin".to_owned(),
                Outcome::Ambiguous(all) => {
                    let all: Vec<String> = all.iter().map(entity).collect();
                    format!("ambiguous {}", all.join(" "))
                }
                Outcome::Unresolved(reason) => reason.code().to_owned(),
                other => format!("{other:?}"),
            };
            (at.text.to_owned(), line_of(code, at.span.start), answer)
        });
        Answers(rows.collect())
    })
}

fn answers(code: &str) -> Answers {
    answers_with(TABLE, code)
}

#[test]
fn a_method_outside_the_body_is_a_member_of_the_type_that_it_names() {
    let code = "\
package m
type A struct{}
type B struct{}
func (a A) Name() {}
func (b *B) Name() {}
func (m Missing) Lost() {}
func use(a A, b *B) {
	a.Name()
	b.Name()
	a.Lost()
	Name()
}
";
    let r = answers(code);
    assert_eq!(r.on(8, "Name"), "Name@4");
    assert_eq!(r.on(9, "Name"), "Name@5");
    // The type of `Lost` is not known: it can be any type of the unit.
    assert_eq!(r.on(10, "Lost"), "member-may-be-in-external-base");
    assert_eq!(r.on(11, "Name"), "no-binding");
}

#[test]
fn a_member_outside_the_body_knows_its_owner() {
    let code = "\
package m
func (a A) Name() {}
type A struct{ x int }
";
    linked(TABLE, code, |facts| {
        let file = facts.inventory().ids().next().expect("one file");
        let owners: Vec<(&str, Option<&str>)> = facts
            .declarations(file)
            .map(|d| {
                let owner = d.owner.and_then(|o| facts.declaration(o));
                (d.name, owner.map(|o| o.name))
            })
            .collect();
        assert_eq!(
            owners,
            [("a", None), ("Name", Some("A")), ("A", None), ("x", None)]
        );
    });
}

#[test]
fn the_member_at_the_smallest_depth_wins() {
    let code = "\
package m
type Deep struct{ v int }
type Left struct{ Deep }
type Right struct{ v int }
type Top struct {
	Left
	Right
}
type Other struct{ v int }
type Tie struct {
	Right
	Other
}
type Open struct {
	Left
	Elsewhere
}
func use(t Top, i Tie, o Open) {
	t.v
	i.v
	o.v
	o.Deep
}
";
    let r = answers(code);
    assert_eq!(r.on(19, "v"), "v@4");
    assert_eq!(r.on(20, "v"), "ambiguous v@4 v@9");
    // `Elsewhere` can hold `v` at a smaller depth than `Deep`.
    assert_eq!(r.on(21, "v"), "member-may-be-in-external-base");
    assert_eq!(r.on(22, "Deep"), "Deep@3");
}

/// Two types of one scope can have a member of one name. They are two entities, and neither is
/// a local name.
#[test]
fn members_of_two_types_with_one_name_are_two_entities() {
    let code = "\
package m
type A struct{}
type B struct{}
func (a A) String() {}
func (b B) String() {}
type T struct {
	A
	B
}
func use(t T) {
	t.String()
}
";
    let r = answers(code);
    assert_eq!(r.on(11, "String"), "ambiguous String@4 String@5");
    linked(TABLE, code, |facts| {
        let file = facts.inventory().ids().next().expect("one file");
        let methods = facts.declarations(file).filter(|d| d.name == "String");
        let bindings = facts.local_bindings(file);
        let bound: Vec<Option<&u32>> = methods.map(|d| bindings.get(&d.id)).collect();
        assert_eq!(bound, [None, None]);
    });
}

#[test]
fn an_embedded_field_declares_a_field_and_names_its_type() {
    let code = "\
package m
type Base struct{ v int }
type Top struct {
	Base
}
func use(t Top) {
	t.Base.v
}
";
    let r = answers(code);
    assert_eq!(r.on(4, "Base"), "Base@2");
    assert_eq!(r.on(7, "Base"), "Base@4");
    assert_eq!(r.on(7, "v"), "v@2");
    // A named field declares its name only.
    assert!(!r.has(2, "v"));
}

#[test]
fn a_name_that_its_scope_binds_already_is_not_declared_again() {
    let code = "\
package m
func f() (int, error) {}
func use() {
	a, err := f()
	b, err := f()
	err
	if true {
		c, err := f()
		err
	}
}
";
    let r = answers(code);
    assert_eq!(r.on(5, "err"), "err@4");
    assert_eq!(r.on(6, "err"), "err@4");
    assert_eq!(r.on(9, "err"), "err@8");
    assert!(!r.has(4, "err") && !r.has(8, "err") && !r.has(5, "b"));
}

#[test]
fn a_key_is_a_field_of_the_written_type_or_a_plain_name() {
    let code = "\
package m
type T struct{ name string }
type Names map[string]int
func use(key string, name string) {
	T{name: key}
	map[string]int{key: 1}
	Names{key: 1}
	Elsewhere{name: 1}
	T{key: 1}
	T{missing: 1}
}
";
    let r = answers(code);
    assert_eq!(r.on(5, "name"), "name@2");
    assert_eq!(r.on(5, "key"), "key@4");
    assert_eq!(r.on(6, "key"), "key@4");
    assert_eq!(r.on(7, "key"), "key@4");
    assert_eq!(r.on(8, "name"), "receiver-unknown");
    // `T` has no field `key`, so the name is a plain name.
    assert_eq!(r.on(9, "key"), "key@4");
    assert_eq!(r.on(10, "missing"), "no-binding");
}

#[test]
fn containers_results_and_conversions_give_their_types() {
    let code = "\
package m
type T struct{ v int }
func two() (int, *T) {}
func use(s []T, m map[string]T, c chan T, f func() *T, x any) {
	a := s[0]
	a.v
	m[\"k\"].v
	b := <-c
	b.v
	for _, e := range s {
		e.v
	}
	for i := range s {
		i.v
	}
	for k, w := range m {
		k.v
		w.v
	}
	n, p := two()
	p.v
	n.v
	f().v
	x.(*T).v
	[]T(x)[0].v
	[]T{}[0].v
	q := two()
	q.v
}
";
    let r = answers(code);
    for line in [6, 7, 9, 11, 18, 21, 23, 24, 25, 26] {
        assert_eq!(r.on(line, "v"), "v@2", "line {line}");
    }
    // An index of a slice, a string key, and a number are no `T`.
    assert_eq!(r.on(14, "v"), "receiver-unknown");
    assert_eq!(r.on(17, "v"), "member-not-found");
    assert_eq!(r.on(22, "v"), "member-not-found");
    // Two results are no value of one name.
    assert_eq!(r.on(28, "v"), "member-not-found");
}

#[test]
fn a_chain_follows_the_written_types() {
    let code = "\
package m
type Item struct {
	tags []Tag
}
type Tag struct{ text string }
type Base struct{}
func (b *Base) Lookup(k string) (*Item, error) {}
type Store struct {
	Base
	items []*Item
}
func (s *Store) Root() *Store {}
func use(s *Store) {
	s.Root().items[0].tags[1].text
	item, err := s.Lookup(\"k\")
	item.tags[0].text
	s.Root().Base.Lookup(\"k\")
}
";
    let r = answers(code);
    assert_eq!(r.on(14, "Root"), "Root@12");
    assert_eq!(r.on(14, "items"), "items@10");
    assert_eq!(r.on(14, "tags"), "tags@3");
    assert_eq!(r.on(14, "text"), "text@5");
    assert_eq!(r.on(15, "Lookup"), "Lookup@7");
    assert_eq!(r.on(16, "tags"), "tags@3");
    assert_eq!(r.on(16, "text"), "text@5");
    assert_eq!(r.on(17, "Lookup"), "Lookup@7");
}

#[test]
fn a_local_name_is_a_binding_of_its_own_unless_the_pack_rebinds() {
    let code = "\
package m
var top int
func use(p int) {
	a := 1
	if true {
		a := 2
	}
}
";
    let bindings = |table: &str| {
        linked(table, code, |facts| {
            let file = facts.inventory().ids().next().expect("one file");
            let all = facts.declarations(file);
            let bound = facts.local_bindings(file);
            let local: Vec<bool> = all.map(|d| bound.contains_key(&d.id)).collect();
            local
        })
    };
    // In the order of the file: `top`, `use`, `p`, `a`, `a`.
    assert_eq!(bindings(TABLE), [false, false, true, true, true]);
    let rebinding = format!("{TABLE}\n[symbols]\nrebinding = true\n");
    assert_eq!(bindings(&rebinding), [false; 5]);
}

/// One reference and its answer, over several files. A declaration is `path:name@line`, and the
/// sites of one entity are joined with `+`.
fn project(files: &[(&str, &str)]) -> Vec<(String, usize, String, String)> {
    let raw = files.iter().map(|(path, code)| RawFile {
        path: ProjectRelativePath::new(path).expect("a project path"),
        bytes: code.as_bytes().to_vec(),
    });
    let inventory = Inventory::new(pack(TABLE), raw.collect()).expect("no path twice");
    let facts = LinkedFacts::link(inventory.parse().expect("every file parses"));
    let path = |file| inventory.file(file).path().as_str();
    let site = |id: scippy_engine::DefId| {
        let d = facts.declaration(id).expect("a declaration");
        let code = inventory.file(id.file()).text();
        let line = line_of(code, d.name_span.start);
        format!("{}:{}@{line}", path(id.file()), d.name)
    };
    let mut rows = Vec::new();
    for file in inventory.ids() {
        for one in facts.references(file) {
            let at = facts.site(file, one);
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => {
                    let sites: Vec<String> = e.sites().iter().map(|s| site(*s)).collect();
                    sites.join("+")
                }
                Outcome::Resolved(Target::Module(unit)) => format!("module {}", path(*unit)),
                Outcome::Resolved(Target::Outside(o)) => format!("outside {}", o.path().join("/")),
                Outcome::Unresolved(reason) => reason.code().to_owned(),
                other => format!("{other:?}"),
            };
            let line = line_of(inventory.file(file).text(), at.span.start);
            rows.push((path(file).to_owned(), line, at.text.to_owned(), answer));
        }
    }
    rows
}

/// The answers of the references with this text on this line of this file.
fn found<'r>(
    rows: &'r [(String, usize, String, String)],
    path: &str,
    line: usize,
    text: &str,
) -> Vec<&'r str> {
    let here = rows
        .iter()
        .filter(|r| r.0 == path && r.1 == line && r.2 == text);
    here.map(|r| r.3.as_str()).collect()
}

#[test]
fn a_method_in_another_file_of_the_unit_is_a_member_with_an_owner() {
    let files = [
        ("a/m.go", "package a\nfunc (t T) Method() {}\n"),
        ("a/t.go", "package a\ntype T struct{ n int }\n"),
        (
            "a/u.go",
            "package a\nfunc use(v T) {\n\tv.Method()\n\tMethod()\n}\n",
        ),
    ];
    let rows = project(&files);
    assert_eq!(found(&rows, "a/u.go", 3, "Method"), ["a/m.go:Method@2"]);
    assert_eq!(found(&rows, "a/u.go", 4, "Method"), ["no-binding"]);

    let raw = files.iter().map(|(path, code)| RawFile {
        path: ProjectRelativePath::new(path).expect("a project path"),
        bytes: code.as_bytes().to_vec(),
    });
    let inventory = Inventory::new(pack(TABLE), raw.collect()).expect("no path twice");
    let facts = LinkedFacts::link(inventory.parse().expect("every file parses"));
    let methods = inventory.id_of("a/m.go").expect("a file");
    let method = facts
        .declarations(methods)
        .find(|d| d.name == "Method")
        .expect("the method");
    let owner = method.owner.expect("an owner");
    assert_eq!(inventory.file(owner.file()).path().as_str(), "a/t.go");
    assert_eq!(facts.declaration(owner).map(|d| d.name), Some("T"));
}

#[test]
fn a_type_of_an_imported_unit_has_the_methods_of_all_its_files() {
    let rows = project(&[
        (
            "app/a.go",
            "package app\nimport \"lib\"\ntype W struct {\n\tlib.T\n}\n\
             func use(v lib.T, w W) {\n\tv.Method()\n\tw.Method()\n\tw.x\n}\n",
        ),
        ("lib/a.go", "package lib\ntype T struct{ x int }\n"),
        ("lib/b.go", "package lib\nfunc (t T) Method() {}\n"),
    ]);
    assert_eq!(found(&rows, "app/a.go", 7, "Method"), ["lib/b.go:Method@2"]);
    assert_eq!(found(&rows, "app/a.go", 8, "Method"), ["lib/b.go:Method@2"]);
    assert_eq!(found(&rows, "app/a.go", 9, "x"), ["lib/a.go:x@2"]);
}

#[test]
fn an_embedded_type_outside_the_project_makes_deeper_members_unknown() {
    let rows = project(&[(
        "app/a.go",
        "package app\nimport \"far/lib\"\ntype Deep struct{ v int }\n\
         type Local struct{ Deep }\ntype W struct {\n\tlib.T\n\tLocal\n}\n\
         func use(w W) {\n\tw.v\n\tw.Other()\n\tw.Local\n}\n",
    )]);
    assert_eq!(
        found(&rows, "app/a.go", 10, "v"),
        ["member-may-be-in-external-base"]
    );
    assert_eq!(
        found(&rows, "app/a.go", 11, "Other"),
        ["member-may-be-in-external-base"]
    );
    assert_eq!(found(&rows, "app/a.go", 12, "Local"), ["app/a.go:Local@7"]);
}

#[test]
fn a_method_on_a_type_of_two_build_variants_belongs_to_both() {
    let rows = project(&[
        (
            "a/m.go",
            "package a\nfunc (t T) M() {}\nfunc use(v T) {\n\tv.M()\n}\n",
        ),
        (
            "a/t_one.go",
            "package a\ntype T struct{}\nfunc (t T) N() {}\n",
        ),
        (
            "a/t_two.go",
            "package a\ntype T struct{}\nfunc (t T) N() {}\nfunc f(v T) {\n\tv.N()\n\tv.M()\n}\n",
        ),
    ]);
    assert_eq!(found(&rows, "a/m.go", 4, "M"), ["a/m.go:M@2"]);
    assert_eq!(
        found(&rows, "a/m.go", 3, "T"),
        ["a/t_one.go:T@2+a/t_two.go:T@2"]
    );
    assert_eq!(
        found(&rows, "a/t_two.go", 5, "N"),
        ["a/t_one.go:N@3+a/t_two.go:N@3"]
    );
    assert_eq!(found(&rows, "a/t_two.go", 6, "M"), ["a/m.go:M@2"]);
}

#[test]
fn a_short_declaration_declares_again_only_in_an_inner_block() {
    let rows = project(&[
        ("a/v.go", "package a\nvar b int\n"),
        (
            "a/a.go",
            "package a\nfunc f(a int) {\n\ta, b := g()\n\ta\n\tb\n}\n\
             func h() (err error) {\n\tx, err := g()\n\terr\n}\n\
             func k(a int) {\n\tif true {\n\t\ta, c := g()\n\t\ta\n\t}\n\ta\n}\n",
        ),
    ]);
    // A parameter is the binding of the function scope: the name reads it.
    assert_eq!(found(&rows, "a/a.go", 3, "a"), ["a/a.go:a@2"]);
    assert_eq!(found(&rows, "a/a.go", 4, "a"), ["a/a.go:a@2"]);
    // A name of another file of the unit is in the unit scope: the function declares anew.
    assert_eq!(found(&rows, "a/a.go", 5, "b"), ["a/a.go:b@3"]);
    assert_eq!(found(&rows, "a/a.go", 8, "err"), ["a/a.go:err@7"]);
    assert_eq!(found(&rows, "a/a.go", 9, "err"), ["a/a.go:err@7"]);
    assert_eq!(found(&rows, "a/a.go", 14, "a"), ["a/a.go:a@13"]);
    assert_eq!(found(&rows, "a/a.go", 16, "a"), ["a/a.go:a@11"]);
}

#[test]
fn a_method_on_an_alias_receiver_is_a_member_of_the_type() {
    let query = format!(
        "{QUERY}\n(type_alias name: (type_identifier) @name type: (_) @value) @definition.variable\n"
    );
    let source = PackSource {
        table: TABLE.to_owned(),
        queries: vec![("q.scm".to_owned(), query)],
        builtin_classes: None,
    };
    let grammars = Grammars::new().with("go", Grammar::new(tree_sitter_go::LANGUAGE));
    let pack = Arc::new(Pack::load(&source, &grammars).expect("the pack loads"));
    let code = "\
package m
type Base struct{}
func (b Base) M() {}
type T struct{ Base }
type A = T
func (a A) M() {}
func use(t T) {
	t.M()
}
";
    let file = RawFile {
        path: ProjectRelativePath::new("m.go").expect("a path"),
        bytes: code.as_bytes().to_vec(),
    };
    let inventory = Inventory::new(pack, vec![file]).expect("one file");
    let linked = LinkedFacts::link(inventory.parse().expect("parses"));
    let id = inventory.ids().next().expect("one");
    for one in linked.references(id) {
        let at = linked.site(id, one);
        if at.text == "M" && line_of(code, at.span.start) == 8 {
            let Outcome::Resolved(Target::Entity(e)) = one.outcome() else {
                return;
            };
            let d = linked.declaration(e.sites()[0]).expect("declared");
            assert_eq!(
                line_of(code, d.name_span.start),
                6,
                "the method of the alias"
            );
        }
    }
}

#[test]
fn a_key_names_a_field_and_never_a_method() {
    let r = answers(
        "\
package m
var Add int
type Set map[int]int
func (s Set) Add() {}
func use() {
	Set{Add: 1}
}
",
    );
    assert_eq!(r.on(6, "Add"), "Add@2");
}

#[test]
fn grouped_results_give_one_type_for_each_name() {
    let r = answers(
        "\
package m
type A struct{ v int }
type B struct{ v int }
func three() (a, b *A, c *B) {}
func one() (t *B) {}
func bare() (*A) {}
func two() (n int, err *B) {}
func use() {
	x, y, z := three()
	x.v
	y.v
	z.v
	o := one()
	o.v
	p := bare()
	p.v
	n, e := two()
	e.v
}
",
    );
    assert_eq!(r.on(10, "v"), "v@2");
    assert_eq!(r.on(11, "v"), "v@2");
    assert_eq!(r.on(12, "v"), "v@3");
    assert_eq!(r.on(14, "v"), "v@3");
    assert_eq!(r.on(16, "v"), "v@2");
    assert_eq!(r.on(18, "v"), "v@3");
}

/// The pack reads no alias, so the type of the method is not known. It can be any type of the
/// unit, and a deeper member of that name is not certain.
#[test]
fn a_method_of_an_unknown_type_hides_deeper_members_of_its_name() {
    let rows = project(&[
        (
            "a/a.go",
            "package a\ntype Base struct{}\nfunc (b Base) M() {}\nfunc (b Base) N() {}\n\
             type T struct{ Base }\nfunc (t T) Own() {}\nfunc use(t T, b Base) {\n\
             \tt.M()\n\tt.N()\n\tt.Own()\n\tb.M()\n}\n",
        ),
        ("a/b.go", "package a\nfunc (a Alias) M() {}\n"),
        (
            "c/c.go",
            "package c\ntype Base struct{}\nfunc (b Base) M() {}\n\
             type T struct{ Base }\nfunc use(t T) {\n\tt.M()\n}\n",
        ),
    ]);
    let hidden = ["member-may-be-in-external-base"];
    assert_eq!(found(&rows, "a/a.go", 8, "M"), hidden);
    assert_eq!(found(&rows, "a/a.go", 9, "N"), ["a/a.go:N@4"]);
    assert_eq!(found(&rows, "a/a.go", 10, "Own"), ["a/a.go:Own@6"]);
    // A type that declares the name itself keeps it.
    assert_eq!(found(&rows, "a/a.go", 11, "M"), ["a/a.go:M@3"]);
    // Another unit has no such method.
    assert_eq!(found(&rows, "c/c.go", 6, "M"), ["c/c.go:M@3"]);
}

#[test]
fn a_literal_that_elides_its_type_is_an_element_of_the_literal_around_it() {
    let code = "\
package m
type T struct{ name string }
type List []T
type Table map[string]List
type Keys map[T]int
func use(name string) {
	Keys{{name: name}: 1}
	List{{name: name}}
	[][]T{{{name: name}}}
	Table{\"a\": {{name: name}}}
	Elsewhere{{name: 1}}
}
";
    let r = answers(code);
    for line in [7, 8, 9, 10] {
        assert_eq!(r.on(line, "name"), "name@2", "line {line}");
    }
    assert_eq!(r.on(11, "name"), "receiver-unknown");
}

#[test]
fn a_label_and_a_value_of_one_name_are_apart() {
    let code = "\
package m
func use(out int) {
out:
	for {
		out = 1
		continue out
	}
	continue gone
}
";
    let r = answers(code);
    assert_eq!(r.on(5, "out"), "out@2");
    assert_eq!(r.on(6, "out"), "out@3");
    assert_eq!(r.on(8, "gone"), "no-binding");
}

/// A grammar can read `f[A](x)` as a call of an element, and `f[A, B](x)` as a conversion.
#[test]
fn a_function_with_type_arguments_is_called() {
    let code = "\
package m
type T struct{ v int }
func one() *T {}
func use() {
	one[int]().v
	a := one[int, int](1)
	a.v
}
";
    let r = answers(code);
    assert_eq!(r.on(5, "v"), "v@2");
    assert_eq!(r.on(7, "v"), "v@2");
}

/// Two files that a build chooses between can declare one name as two kinds of type.
#[test]
fn every_class_of_a_name_counts() {
    let code = "\
package m
type T []int
type T struct{ v int }
func use(t T) {
	t.v
}
";
    assert_eq!(answers(code).on(5, "v"), "v@3");
}

#[test]
fn a_key_that_stays_in_its_module_is_no_field_of_an_outside_type() {
    let table = TABLE.replace("[types]\n", "[types]\ncapitalized_exports = true\n");
    let code = "\
package m
import \"example.com/out\"
var key int
func use() {
	out.Set{key: 1}
	out.Set{Key: 1}
}
";
    let r = answers_with(&table, code);
    assert_eq!(r.on(5, "key"), "key@3");
    assert_eq!(r.on(6, "Key"), "receiver-unknown");
}

#[test]
fn a_value_of_a_named_function_type_is_called() {
    let code = "\
package m
type T struct{ v int }
type Make func() *T
func use(m Make) {
	m().v
}
";
    assert_eq!(answers(code).on(5, "v"), "v@2");
}
