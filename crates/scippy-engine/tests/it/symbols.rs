//! What the `[symbols]` table of a pack says about files and about the project.

use scippy_engine::{Claim, Grammar, Grammars, Pack, PackSource, Prefixes};
use scippy_model::ProjectRelativePath;

fn pack(module: &str) -> Pack {
    let table = format!(
        r#"
        [pack]
        id = "t"
        name = "T"
        grammar = "python"
        extensions = [".py"]
        queries = ["q.scm"]

        [symbols]
        module = "{module}"

        [symbols.project]
        manifest = "m.toml"
        name = ["a.name", "b.name"]
        version = ["a.version"]

        [paths]
        separator = "."
        climb = "."
        templates = ["{{path}}.py"]
        package_file = "__init__.py"
        steps = ["roots"]

        [[paths.manifests]]
        file = "m.toml"
        "#
    );
    let source = PackSource {
        table,
        queries: vec![("q.scm".to_owned(), "(module) @scope".to_owned())],
        builtin_classes: None,
    };
    let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
    Pack::load(&source, &grammars).expect("the pack loads")
}

fn path(text: &str) -> ProjectRelativePath {
    ProjectRelativePath::new(text).expect("a project path")
}

#[test]
fn a_package_file_stands_for_its_folder() {
    let pack = pack("package");
    let names = |p: &str| pack.module_names(&path(p), &Prefixes::default()).join("/");
    assert_eq!(names("a/b.py"), "a/b");
    assert_eq!(names("a/b/__init__.py"), "a/b");
    // The package file of the project root has no module name.
    assert_eq!(names("__init__.py"), "");
    let hides = |p: &str| pack.hidden_by(&path(p)).map(|w| w.as_str().to_owned());
    assert_eq!(hides("a.py").as_deref(), Some("a/__init__.py"));
    // A package file never hides itself.
    assert_eq!(hides("a/__init__.py"), None);
    assert_eq!(hides("__init__.py"), None);
}

#[test]
fn without_packages_each_file_is_a_module() {
    let pack = pack("file");
    let names = pack.module_names(&path("a/__init__.py"), &Prefixes::default());
    assert_eq!(names, ["a", "__init__"]);
    assert_eq!(pack.hidden_by(&path("a.py")), None);
}

#[test]
fn an_ending_alone_is_no_source_file() {
    let pack = pack("file");
    assert_eq!(pack.claims_name("a.py"), Some(Claim::Source));
    assert_eq!(pack.claims_name("m.toml"), Some(Claim::Manifest));
    assert_eq!(pack.claims_name(".py"), None);
}

#[test]
fn the_first_key_with_a_text_names_the_project() {
    let pack = pack("file");
    let named = |text: &str| {
        let doc = pack.manifest(&path("m.toml"), text)?;
        Some(pack.symbols().project_name(&doc))
    };
    let found = named("a.name = 1\nb.name = \"n\"\n").expect("a manifest");
    assert_eq!(found.name.as_deref(), Some("n"));
    assert_eq!(found.version, None);
    assert_eq!(named("[a"), None);
}
