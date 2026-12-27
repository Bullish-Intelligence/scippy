//! Classes that have the members of other classes as their own, bases outside the project with
//! known members, and calls of built-in functions that the code can declare too.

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
class = ["error", "int"]
function = ["new"]

[types]
class_order = "breadth"
base_members = { error = ["Error"] }
"#;

const QUERY: &str = r##"
((function_declaration) @scope (#set! scope.in-order "true"))
((method_declaration) @scope (#set! scope.in-order "true"))
(type_spec) @scope
((function_declaration name: (identifier) @name) @definition.function)
((function_declaration name: (identifier) @name result: (_) @returns) @definition.function)
((method_declaration
  receiver: (parameter_list (parameter_declaration type: (type_identifier) @member-of))
  name: (field_identifier) @name body: (_) @body) @definition.function
  (#set! definition.namespace "field"))
((method_elem name: (field_identifier) @name) @definition.function
  (#set! definition.namespace "field"))

((type_spec name: (type_identifier) @name type: (struct_type) @body) @definition.class
  (#set! definition.namespace "any"))
((type_spec name: (type_identifier) @name type: (type_identifier) @body @type) @definition.class
  (#set! definition.namespace "any"))
((type_spec name: (type_identifier) @name type: (interface_type) @body) @definition.interface
  (#set! definition.namespace "any"))
((type_spec name: (type_identifier) @name type: (interface_type
  (type_elem . (type_identifier) @base .))) @definition.interface
  (#set! definition.bases "merged"))
((type_spec name: (type_identifier) @name type: (struct_type (field_declaration_list
  (field_declaration !name type: (type_identifier) @base)))) @definition.class)

(field_declaration name: (field_identifier) @name) @definition.field
(parameter_declaration name: (identifier) @name @definition.parameter type: (_) @type)
((type_parameter_declaration name: (identifier) @name @definition.type_parameter)
  (#set! definition.namespace "any"))
(short_var_declaration left: (expression_list (identifier) @name @definition.variable)
  right: (expression_list (_) @value))

(selector_expression operand: (_) @expr.head field: (field_identifier) @expr.member) @expr.attr
(call_expression function: (_) @expr.head) @expr.call
((call_expression function: (identifier) @expr.builtin
  arguments: (argument_list . (_) @expr.head)) @expr.cast
  (#eq? @expr.builtin "new"))
(pointer_type (_) @expr.head) @expr.wrap

(identifier) @reference
(type_identifier) @reference.type
(selector_expression
  operand: (_) @reference.object
  field: (field_identifier) @reference.member) @reference.qualified
"##;

/// For each name after a dot, in the order of the text: the lines of its targets.
fn members(code: &str) -> Vec<(String, Vec<usize>)> {
    let source = PackSource {
        table: TABLE.to_owned(),
        queries: vec![("q.scm".to_owned(), QUERY.to_owned())],
        builtin_classes: None,
    };
    let grammars = Grammars::new().with("go", Grammar::new(tree_sitter_go::LANGUAGE));
    let pack = Arc::new(Pack::load(&source, &grammars).expect("the pack loads"));
    let file = RawFile {
        path: ProjectRelativePath::new("m.go").expect("a project path"),
        bytes: code.as_bytes().to_vec(),
    };
    let inventory = Inventory::new(pack, vec![file]).expect("one file");
    let linked = LinkedFacts::link(inventory.parse().expect("the file parses"));
    let file = inventory.ids().next().expect("one file");
    let line = |at: u32| code[..at as usize].matches('\n').count() + 1;
    let of = |e: &scippy_engine::Entity| {
        let site = linked.declaration(e.sites()[0]).expect("a declaration");
        line(site.name_span.start)
    };
    let found = linked.references(file).iter().filter_map(|one| {
        let site = linked.site(file, one);
        let lines = match one.outcome() {
            Outcome::Resolved(Target::Entity(e)) => vec![of(e)],
            Outcome::Ambiguous(all) => all.iter().map(of).collect(),
            _ => Vec::new(),
        };
        (code[..site.span.start as usize].ends_with('.')).then(|| (site.text.to_owned(), lines))
    });
    found.collect()
}

fn expect(code: &str, expected: &[(&str, &[usize])]) {
    let expected: Vec<(String, Vec<usize>)> = expected
        .iter()
        .map(|(name, lines)| ((*name).to_owned(), lines.to_vec()))
        .collect();
    assert_eq!(members(code), expected);
}

#[test]
fn a_type_has_the_body_of_the_type_that_it_is_written_as_at_its_own_depth() {
    expect(
        "\
package m
type U struct{ f int }
func (u U) m() {}
type T U
type X struct{ f int }
type W struct{ X }
type S struct {
T
W
}
func g(s S) {
s.f
s.m
}
",
        &[("f", &[2]), ("m", &[])],
    );
}

#[test]
fn merged_bases_are_at_the_depth_of_their_class() {
    expect(
        "\
package m
type J interface{ m() }
type I interface{ J }
type X struct{}
func (x X) m() {}
type E struct{ X }
type S struct {
I
E
}
func g(s S) {
s.m
}
",
        &[("m", &[2])],
    );
}

#[test]
fn a_base_with_known_members_hides_only_those() {
    expect(
        "\
package m
type X struct{}
func (x X) Error() {}
func (x X) other() {}
type E struct{ X }
type Er error
type S struct {
error
E
}
type R struct {
Er
E
}
func g(s S, r R) {
s.Error
s.other
r.Error
r.other
}
",
        &[
            ("Error", &[]),
            ("other", &[4]),
            ("Error", &[]),
            ("other", &[4]),
        ],
    );
}

#[test]
fn a_type_parameter_is_no_member() {
    expect(
        "\
package m
type X struct{ V int }
type S[V int] struct{ X }
func g(s S) {
s.V
}
",
        &[("V", &[2])],
    );
}

#[test]
fn a_call_of_a_built_in_name_that_the_code_declares_is_a_call_of_the_declaration() {
    expect(
        "\
package m
type T struct{ f int }
type U struct{ f int }
func g(t T) {
a := new(T)
a.f
new := h
b := new(t)
b.f
}
func h(t T) U {}
",
        &[("f", &[2]), ("f", &[3])],
    );
}

#[test]
fn a_wildcard_never_takes_a_comment() {
    expect(
        "\
package m
type T struct{ f int }
func g(p * /* c */ T) {
p.f
}
",
        &[("f", &[2])],
    );
}
