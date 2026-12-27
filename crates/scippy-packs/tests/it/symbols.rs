//! The names of the symbols: what the `[symbols]` table of each pack and the rules of the generic
//! pack give.

use std::fs;

use scip::types::symbol_information::Kind;
use scippy_core::{
    DeclKind, Identity, LanguagePack, Manifest, PackDocument, Package, ProjectModel,
    ProjectRelativePath, Reach, Scope,
};

use crate::harness;

fn path(text: &str) -> ProjectRelativePath {
    ProjectRelativePath::new(text).expect("a project path")
}

fn model(pack: &dyn LanguagePack, manifest: Option<&str>) -> Box<dyn ProjectModel> {
    let prepared = pack
        .prepare(&Default::default())
        .expect("the pack prepares");
    let manifests: Vec<Manifest> = manifest
        .map(|text| Manifest {
            path: path(prepared.root_manifest().expect("a root manifest")),
            text: text.to_owned(),
        })
        .into_iter()
        .collect();
    prepared.project_model(&[], &manifests, &mut |problem| panic!("{problem:?}"))
}

fn scope(kind: DeclKind, name: &str) -> Scope {
    Scope {
        kind,
        name: name.to_owned(),
    }
}

fn identity(pack: &dyn LanguagePack, scopes: &[Scope], declaration: Scope) -> Identity {
    let document = PackDocument::new(path("m"));
    model(pack, None).identity(&document, scopes, &declaration, &[])
}

fn package(manifest: &str) -> Package {
    model(scippy_packs::python(), Some(manifest)).package()
}

#[test]
fn the_poetry_table_names_a_project_without_a_project_table() {
    let poetry = package("[tool.poetry]\nname = \"old\"\nversion = \"2\"\n");
    assert_eq!(
        (poetry.name.as_str(), poetry.version.as_str()),
        ("old", "2")
    );
    // Each of the two comes from the first key that has it.
    let both =
        package("[project]\nname = \"new\"\n[tool.poetry]\nname = \"old\"\nversion = \"2\"\n");
    assert_eq!((both.name.as_str(), both.version.as_str()), ("new", "2"));
    // A version without a name says nothing.
    let unnamed = package("[project]\nversion = \"3\"\n");
    assert_eq!(
        (unnamed.name.as_str(), unnamed.version.as_str()),
        ("workspace", "")
    );
}

#[test]
fn a_type_parameter_is_local_to_its_file() {
    let owner = [scope(DeclKind::Class, "S")];
    let found = identity(
        scippy_packs::rust(),
        &owner,
        scope(DeclKind::TypeParameter, "T"),
    );
    assert_eq!(found.reach, Reach::Document);
}

#[test]
fn a_parameter_has_a_global_symbol_only_when_another_file_can_name_it() {
    let reach = |pack: &dyn LanguagePack, scopes: &[Scope]| {
        identity(pack, scopes, scope(DeclKind::Parameter, "x")).reach
    };
    let function = scope(DeclKind::Function, "f");
    let python = scippy_packs::python();
    assert_eq!(
        reach(python, std::slice::from_ref(&function)),
        Reach::Global
    );
    let nested = [function.clone(), scope(DeclKind::Function, "g")];
    assert_eq!(reach(python, &nested), Reach::Document);
    // A lambda has no name, and no other file can call it.
    let lambda = [scope(DeclKind::Function, "@12")];
    assert_eq!(reach(python, &lambda), Reach::Document);
    assert_eq!(reach(scippy_packs::rust(), &[function]), Reach::Document);
}

#[test]
fn a_rust_function_in_a_type_is_a_method_and_a_name_outside_has_no_kind() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    let code = "use std::fmt;\npub struct S;\nimpl S {\n    pub fn m(&self) {}\n}\npub trait T {\n    fn t(&self);\n}\npub fn free() {}\n";
    fs::write(dir.path().join("src/lib.rs"), code).unwrap();
    let indexed = harness::index_at(scippy_packs::rust(), dir.path());

    let kind = |name: &str| {
        let symbols = &indexed.document("src/lib.rs").unwrap().symbols;
        let found = symbols.iter().find(|s| s.display_name == name);
        found
            .unwrap_or_else(|| panic!("no {name}: {symbols:?}"))
            .kind
            .enum_value()
            .unwrap()
    };
    assert_eq!(kind("m"), Kind::Method);
    assert_eq!(kind("t"), Kind::Method);
    assert_eq!(kind("free"), Kind::Function);

    // The module outside has the name of its last segment.
    let outside = &indexed.index.external_symbols;
    for name in ["std", "fmt"] {
        assert!(
            outside.iter().any(|s| s.display_name == name),
            "{outside:?}"
        );
    }
    let fmt = outside.iter().find(|s| s.display_name == "fmt").unwrap();
    assert_eq!(fmt.kind.enum_value(), Ok(Kind::UnspecifiedKind));
}
