//! A name that declares one thing and reads another one reaches the facts and the SCIP index as
//! both.

use std::fs;

use scippy_core::{DataPack, IndexRequest, PreparedWorkspace, analyze};
use scippy_engine::{Pack, PackSource};
use scippy_model::{ReferenceUse, Target};

const TABLE: &str = r#"
[pack]
id = "small"
name = "Small"
grammar = "go"
extensions = [".go"]
queries = ["q.scm"]

[namespaces]
split_types = true
"#;

const QUERY: &str = r##"
((type_spec name: (type_identifier) @name type: (struct_type) @body) @definition.class
  (#set! definition.namespace "any"))
((field_declaration !name type: (type_identifier) @name @type) @definition.field
  (#set! definition.also-reference "true"))
(type_spec name: (type_identifier) @name type: (struct_type (field_declaration_list
  (field_declaration !name type: (type_identifier) @base)))) @definition.class
(type_identifier) @reference.type
(type_spec) @scope
"##;

#[test]
fn an_embedded_field_is_a_definition_and_a_reference_at_one_place() {
    let source = PackSource {
        table: TABLE.to_owned(),
        queries: vec![("q.scm".to_owned(), QUERY.to_owned())],
        builtin_classes: None,
    };
    let pack = Pack::load(&source, &scippy_packs::grammars()).expect("the pack loads");
    let pack = DataPack::new(pack);
    let dir = tempfile::tempdir().expect("a folder");
    let code = "package m\ntype Base struct{}\ntype Top struct {\n\tBase\n}\n";
    fs::write(dir.path().join("m.go"), code).expect("a file");
    let request = IndexRequest::new(dir.path().to_path_buf(), dir.path().join("index.scip"));
    let workspace = PreparedWorkspace::new(&request, &[&pack]).expect("a workspace");
    let result = analyze(&workspace).expect("an analysis");
    let snapshot = result.snapshot();
    let at = code.rfind("Base").expect("the field") as u32;
    let file = &snapshot.files[0];
    let name = |id: scippy_model::EntityId| snapshot.entities[id.0 as usize].symbol.clone();
    let declared: Vec<String> = file
        .sites
        .iter()
        .filter(|s| s.name.start == at)
        .map(|s| name(s.entity))
        .collect();
    let read: Vec<(ReferenceUse, String)> = file
        .references
        .iter()
        .filter(|r| r.span.start == at)
        .filter_map(|r| match r.outcome.target() {
            Some(Target::Entity(id)) => Some((r.usage, name(*id))),
            _ => None,
        })
        .collect();
    assert_eq!(declared.len(), 1);
    assert!(declared[0].ends_with("Top#Base."), "{declared:?}");
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].0, ReferenceUse::Use);
    assert!(read[0].1.ends_with("m/Base#"), "{read:?}");
}
