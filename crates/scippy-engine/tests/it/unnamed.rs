//! Types without a name, classes that are written as another type, and skipped names.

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
skip_dirs = ["vendor"]
skip_prefixes = ["_"]
queries = ["q.scm"]

[namespaces]
split_types = true

[types]
class_order = "breadth"

[types.iterate]
map = "0"

[types.index]
slice = "0"
map = "1"
"#;

const QUERY: &str = r##"
((var_spec type: (slice_type element: (struct_type "struct" @name) @definition.class @body))
  (#set! definition.unnamed "true") (#set! definition.namespace "type"))
(slice_type element: (struct_type) @scope)
((type_spec name: (type_identifier) @name type: (struct_type) @body) @definition.class
  (#set! definition.namespace "any"))
((type_spec name: (type_identifier) @name type: [(slice_type) (map_type) (type_identifier)] @type)
  @definition.class (#set! definition.namespace "any"))
(type_spec) @scope
(field_declaration name: (field_identifier) @name) @definition.field
(var_spec name: (identifier) @name @definition.variable type: (_) @type)
(range_clause left: (expression_list . (identifier) @name @definition.variable) right: (_) @iter)

(selector_expression operand: (_) @expr.head field: (field_identifier) @expr.member) @expr.attr
(index_expression operand: (_) @expr.head) @expr.index
((slice_type element: (_) @expr.arg) @expr.index (#set! expr.class "slice"))
((map_type key: (_) @expr.arg value: (_) @expr.arg) @expr.index (#set! expr.class "map"))

(identifier) @reference
(type_identifier) @reference.type
(selector_expression
  operand: (_) @reference.object
  field: (field_identifier) @reference.member) @reference.qualified
"##;

fn pack() -> Arc<Pack> {
    let source = PackSource {
        table: TABLE.to_owned(),
        queries: vec![("q.scm".to_owned(), QUERY.to_owned())],
        builtin_classes: None,
    };
    let grammars = Grammars::new().with("go", Grammar::new(tree_sitter_go::LANGUAGE));
    Arc::new(Pack::load(&source, &grammars).expect("the pack loads"))
}

/// The declarations, and for each member that a reference reads: its name and the line of its
/// declaration, or `None`.
fn read(code: &str) -> (Vec<String>, Vec<(String, Option<usize>)>) {
    let file = RawFile {
        path: ProjectRelativePath::new("m.go").expect("a project path"),
        bytes: code.as_bytes().to_vec(),
    };
    let inventory = Inventory::new(pack(), vec![file]).expect("one file");
    let linked = LinkedFacts::link(inventory.parse().expect("the file parses"));
    let file = inventory.ids().next().expect("one file");
    let line = |at: u32| code[..at as usize].matches('\n').count() + 1;
    let declarations = linked.declarations(file).map(|d| d.name.to_owned());
    let members = linked.references(file).iter().filter_map(|one| {
        let site = linked.site(file, one);
        let target = match one.outcome() {
            Outcome::Resolved(Target::Entity(e)) => e.sites().first().copied(),
            _ => None,
        };
        let target = target.and_then(|id| linked.declaration(id));
        (code[..site.span.start as usize].ends_with('.')).then(|| {
            (
                site.text.to_owned(),
                target.map(|d| line(d.name_span.start)),
            )
        })
    });
    (declarations.collect(), members.collect())
}

#[test]
fn a_type_without_a_name_has_its_own_members_and_is_no_declaration() {
    let (declarations, members) = read(
        "\
package m
var a []struct{ name int }
var b []struct{ name int }
var _ = a[0].name
var _ = b[0].name
var _ = a[0].other
",
    );
    assert_eq!(declarations, ["a", "name", "b", "name"]);
    assert_eq!(
        members,
        [
            ("name".to_owned(), Some(2)),
            ("name".to_owned(), Some(3)),
            ("other".to_owned(), None),
        ]
    );
}

#[test]
fn a_class_that_is_written_as_a_container_is_read_as_one() {
    let (_, members) = read(
        "\
package m
type T struct{ name int }
type List []T
type Deeper List
type Self Self
var a List
var b Deeper
var c Self
var _ = a[0].name
var _ = b[0].name
var _ = c[0].name
",
    );
    assert_eq!(
        members,
        [
            ("name".to_owned(), Some(2)),
            ("name".to_owned(), Some(2)),
            ("name".to_owned(), None),
        ]
    );
}

#[test]
fn a_pack_skips_folders_by_name_and_everything_by_prefix() {
    let pack = pack();
    assert!(pack.skips("vendor"));
    assert!(pack.skips("_examples"));
    assert!(!pack.skips("examples"));
}
