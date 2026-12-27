//! The symbols of a data pack whose modules are folders: one namespace holds the whole module
//! path, which starts with the prefix of the nearest manifest.

use scippy_core::{
    DataPack, IndexRequest, LanguagePack, PreparedWorkspace, analyze as run_analysis,
};
use scippy_engine::{Grammar, Grammars, Pack, PackSource};

use crate::pack::project;

const TABLE: &str = r#"[pack]
id = "folders"
name = "Folders"
grammar = "python"
extensions = [".py"]
queries = ["all.scm"]

[unit]
of = "folder"

[paths]
separator = "/"
climb = "."
templates = []
steps = ["roots"]

[[paths.manifests]]
file = "mod.toml"
prefix = "module"
requirements = { list = "require", name = "name", version = "version" }

[symbols]
module = "folder"

[symbols.project]
manifest = "mod.toml"
name = ["module"]
version = ["release"]
"#;

const QUERIES: &str = "(expression_statement (assignment
  left: (identifier) @import.name
  right: (string (string_content) @import.module))) @import
(call function: (identifier) @reference)
(function_definition name: (identifier) @name body: (_) @body) @definition.function
";

fn pack() -> DataPack {
    let source = PackSource {
        table: TABLE.to_owned(),
        queries: vec![("all.scm".to_owned(), QUERIES.to_owned())],
        builtin_classes: None,
    };
    let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
    DataPack::new(Pack::load(&source, &grammars).expect("the pack loads"))
}

#[test]
fn the_symbols_of_a_module_are_its_whole_path_and_an_outside_one_has_its_package() {
    let (dir, request) = project(&[
        (
            "mod.toml",
            "module = \"ex.com/m\"\nrequire = [{ name = \"dep.org/x\", version = \"v1.2.0\" }]\n",
        ),
        (
            "main.py",
            "a = \"dep.org/x/pkg\"\nb = \"other.org/y\"\na()\nb()\n",
        ),
    ]);
    std::fs::create_dir(dir.path().join("sub")).expect("a folder");
    std::fs::write(dir.path().join("sub/s.py"), "def f():\n    pass\n").expect("a file");
    let symbols = index(&request);
    for expected in [
        "scippy folders ex.com/m . `ex.com/m`/",
        "scippy folders ex.com/m . `ex.com/m/sub`/f().",
        "scippy folders dep.org/x v1.2.0 `dep.org/x/pkg`/",
        "scippy folders other.org . `other.org/y`/",
    ] {
        assert!(
            symbols.iter().any(|s| s.ends_with(expected)),
            "{expected}: {symbols:#?}"
        );
    }
}

/// The symbols of the project and the ones outside it.
fn index(request: &IndexRequest) -> Vec<String> {
    let pack = pack();
    let packs: [&dyn LanguagePack; 1] = [&pack];
    let result = PreparedWorkspace::new(request, &packs)
        .and_then(|workspace| run_analysis(&workspace))
        .expect("the run works");
    let snapshot = result.snapshot();
    let own = snapshot.entities.iter().map(|e| e.symbol.clone());
    own.chain(snapshot.outside.iter().map(|e| e.key.clone()))
        .collect()
}
