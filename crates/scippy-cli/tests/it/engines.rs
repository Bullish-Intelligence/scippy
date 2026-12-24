//! The two Python engines index one small project. They give the same definitions with the same
//! symbols and the same links. The Scippy engine reports a file with a syntax error, and it
//! never indexes an ignored file.

use crate::common;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Output;

use protobuf::Message;
use scip::types::{Index, SymbolRole, occurrence::Typed_range};

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn project(root: &Path) {
    write(
        root,
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"1\"\n",
    );
    write(root, "app/__init__.py", "");
    write(
        root,
        "app/base.py",
        "class Base:\n    def run(self):\n        return helper()\n\n\ndef helper():\n    return 1\n",
    );
    write(
        root,
        "app/main.py",
        "from app.base import Base, helper\n\n\nclass Child(Base):\n    def run(self):\n        return helper()\n\n\ndef go():\n    return len([Child().run()])\n",
    );
    write(root, "broken.py", "def (:\n");
    write(root, "node_modules/dep.py", "def dep():\n    return 1\n");
}

/// Index `root` with `engine`. Return the index and the process output.
fn index(root: &Path, engine: &str) -> (Index, Output) {
    let output = root.join(format!("{engine}.scip"));
    let run = common::scippy()
        .args([
            "index",
            root.to_str().unwrap(),
            "--engine",
            engine,
            "--output",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        common::finished(&run),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let index = Index::parse_from_bytes(&fs::read(&output).unwrap()).unwrap();
    (index, run)
}

/// The occurrences of the index as (path, range, symbol), for the definitions or the references.
fn occurrences(index: &Index, definitions: bool) -> BTreeSet<(String, Vec<i32>, String)> {
    index
        .documents
        .iter()
        .flat_map(|d| d.occurrences.iter().map(move |o| (d, o)))
        .filter(|(_, o)| (o.symbol_roles & SymbolRole::Definition as i32 != 0) == definitions)
        .map(|(d, o)| (d.relative_path.clone(), range(o), o.symbol.clone()))
        .collect()
}

/// The range of an occurrence: line, first column, and last column. A range over several lines
/// has the line and the column of both ends.
fn range(occurrence: &scip::types::Occurrence) -> Vec<i32> {
    match &occurrence.typed_range {
        Some(Typed_range::SingleLineRange(r)) => vec![r.line, r.start_character, r.end_character],
        Some(Typed_range::MultiLineRange(r)) => {
            vec![r.start_line, r.start_character, r.end_line, r.end_character]
        }
        _ => Vec::new(),
    }
}

#[test]
fn both_engines_give_the_same_definitions_and_the_expected_links() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (stack, _) = index(dir.path(), "stack-graphs");
    let (scippy, _) = index(dir.path(), "scippy");
    // Only the Scippy engine keeps the file with the syntax error: its facts stay.
    let definitions = |index: &Index| -> BTreeSet<_> {
        occurrences(index, true)
            .into_iter()
            .filter(|(path, _, _)| path != "broken.py")
            .collect()
    };
    assert!(definitions(&stack).len() > 5, "{:?}", definitions(&stack));
    assert_eq!(definitions(&scippy), definitions(&stack));
    // The links: the imports and the uses of `helper` and `Base` in `app/main.py` name the
    // declarations in `app/base.py`.
    let links = [
        ((0, 21, 25), "scippy python demo 1 app/base/Base#"),
        ((0, 27, 33), "scippy python demo 1 app/base/helper()."),
        ((3, 12, 16), "scippy python demo 1 app/base/Base#"),
        ((5, 15, 21), "scippy python demo 1 app/base/helper()."),
    ];
    for (name, index) in [("stack-graphs", &stack), ("scippy", &scippy)] {
        let references = occurrences(index, false);
        for ((line, start, end), symbol) in links {
            let found = references.iter().any(|(path, range, s)| {
                path == "app/main.py"
                    && range[0] == line
                    && range[1] == start
                    && range[2] == end
                    && s == symbol
            });
            assert!(
                found,
                "{name}: no link to {symbol} at line {line}: {references:?}"
            );
        }
    }
}

#[test]
fn the_scippy_engine_reports_a_file_with_a_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (_, run) = index(dir.path(), "scippy");
    assert_eq!(run.status.code(), Some(common::EXIT_INCOMPLETE));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("syntax-error") && stderr.contains("broken.py"),
        "{stderr}"
    );
}

#[test]
fn an_ignored_file_is_not_indexed_by_either_engine() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    for engine in ["stack-graphs", "scippy"] {
        let (index, _) = index(dir.path(), engine);
        let paths: Vec<_> = index
            .documents
            .iter()
            .map(|d| d.relative_path.as_str())
            .collect();
        assert!(paths.contains(&"app/main.py"), "{engine}: {paths:?}");
        assert!(
            !paths.iter().any(|p| p.contains("node_modules")),
            "{engine}: {paths:?}"
        );
    }
}

/// The engine takes its search roots from every manifest that the pack claims, also a manifest
/// of a package below the root. The project model reads the manifest of the root only.
#[test]
fn the_scippy_engine_reads_the_manifest_of_a_nested_package() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"1\"\n",
    );
    write(
        root,
        "tools/pkg/pyproject.toml",
        "[tool.setuptools.package-dir]\n\"\" = \"lib\"\n",
    );
    write(root, "tools/pkg/lib/inner/__init__.py", "");
    write(
        root,
        "tools/pkg/lib/inner/core.py",
        "def work():\n    return 1\n",
    );
    write(
        root,
        "tools/pkg/app.py",
        "from inner.core import work\n\nwork()\n",
    );
    let (index, _) = index(root, "scippy");
    let links: Vec<_> = occurrences(&index, false)
        .into_iter()
        .filter(|(path, range, _)| path == "tools/pkg/app.py" && range[0] == 2)
        .map(|(_, _, symbol)| symbol)
        .collect();
    assert_eq!(
        links,
        ["scippy python demo 1 tools/pkg/lib/inner/core/work()."]
    );
}

/// The override relationships of the index: each symbol with the symbols that it implements.
fn implementations(index: &Index) -> BTreeSet<(String, String)> {
    index
        .documents
        .iter()
        .flat_map(|d| &d.symbols)
        .flat_map(|s| {
            s.relationships
                .iter()
                .filter(|r| r.is_implementation)
                .map(|r| (s.symbol.clone(), r.symbol.clone()))
        })
        .collect()
}

#[test]
fn both_engines_give_the_same_override_relationships() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (stack, _) = index(dir.path(), "stack-graphs");
    let (scippy, _) = index(dir.path(), "scippy");
    let expected = BTreeSet::from([(
        "scippy python demo 1 app/main/Child#run().".to_owned(),
        "scippy python demo 1 app/base/Base#run().".to_owned(),
    )]);
    assert_eq!(implementations(&stack), expected);
    assert_eq!(implementations(&scippy), expected);
}

#[test]
fn the_scippy_engine_gives_the_reason_of_the_engine_for_a_reference_without_a_target() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "m.py", "def f():\n    return undefined_name\n");
    for (engine, reason) in [("stack-graphs", "no-path"), ("scippy", "no-binding")] {
        let run = common::scippy()
            .args([
                "index",
                dir.path().to_str().unwrap(),
                "--json",
                "--engine",
                engine,
                "--output",
            ])
            .arg(dir.path().join("out.scip"))
            .output()
            .unwrap();
        assert!(
            common::finished(&run),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
        let reasons = &json["value"]["references"]["unresolved_reasons"];
        assert_eq!(reasons[reason], 1, "{engine}: {reasons}");
    }
}

/// The definitions of a file `m.py` for both engines: line, columns, and symbol of each one.
fn definitions_of(source: &str) -> [BTreeSet<(Vec<i32>, String)>; 2] {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "m.py", source);
    ["stack-graphs", "scippy"].map(|engine| {
        let (index, _) = index(dir.path(), engine);
        occurrences(&index, true)
            .into_iter()
            .map(|(_, range, symbol)| (range, symbol))
            .collect()
    })
}

/// A lambda holds its parameters in a scope of its own, so no other document can name them. The
/// parameter of a lambda is a local symbol, also when the function around it has a parameter of
/// the same name. A comprehension has no such scope: its variable is a variable of the function,
/// or of the module.
#[test]
fn both_engines_give_the_parameter_of_a_lambda_a_local_symbol() {
    let source = "def f(item):
    g = lambda item: item
    h = lambda a: (lambda b: a + b)
    return [x for x in item], (y for y in item), {k: v for k, v in item}


class C:
    base = 3
    q = lambda self, n: n

    def m(self, size=base):
        return size


top = lambda t: t
squares = [i for i in range(3)]
pairs = (j for j in range(3))
";
    let [stack, scippy] = definitions_of(source);
    assert_eq!(scippy, stack);
    let at = |line: i32, column: i32| {
        scippy
            .iter()
            .find(|(range, _)| range[0] == line && range[1] == column)
            .map(|(_, symbol)| symbol.as_str())
            .unwrap_or_default()
    };
    // `item` of the lambda, `a` and `b` of the nested lambdas, `n` of the lambda in the class
    // body, and `t` of the lambda at the top.
    for (line, column) in [(1, 15), (2, 15), (2, 26), (8, 21), (14, 13)] {
        assert!(
            at(line, column).starts_with("local "),
            "{line}:{column} {}",
            at(line, column)
        );
    }
    assert_eq!(at(0, 6), "scippy python workspace . m/f().(item)");
}

/// Python reads the default value of a method in the class scope, so it names a class variable.
/// The Stack Graphs path refuses the link, and it goes away with that path.
#[test]
fn a_default_value_in_a_class_body_names_a_class_variable() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "m.py",
        "class C:\n    base = 3\n\n    def m(self, size=base):\n        return size\n",
    );
    let (index, _) = index(dir.path(), "scippy");
    let links: Vec<_> = occurrences(&index, false)
        .into_iter()
        .filter(|(_, range, _)| range[0] == 3 && range[1] == 21)
        .map(|(_, _, symbol)| symbol)
        .collect();
    assert_eq!(links, ["scippy python workspace . m/C#base."]);
}

/// The symbol that an index gives to the reference at `line` and `start` of `m.py`.
fn symbol_at(index: &Index, line: i32, start: i32) -> Option<String> {
    occurrences(index, false)
        .into_iter()
        .find(|(path, range, _)| path == "m.py" && range[0] == line && range[1] == start)
        .map(|(_, _, symbol)| symbol)
}

#[test]
fn both_engines_give_a_name_of_the_standard_library_the_same_symbol() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "m.py",
        "from typing import Optional\nimport json\n\n\ndef f(x: Optional[int]) -> str:\n    return json.dumps(x)\n",
    );
    let (stack, _) = index(dir.path(), "stack-graphs");
    let (scippy, _) = index(dir.path(), "scippy");
    // Stack Graphs links the module and the name in the import statement only.
    for (line, start) in [(0, 5), (0, 19)] {
        let wanted = symbol_at(&stack, line, start).unwrap_or_else(|| {
            panic!(
                "no link at {line}:{start}: {:?}",
                occurrences(&stack, false)
            )
        });
        assert_eq!(
            symbol_at(&scippy, line, start),
            Some(wanted),
            "{line}:{start}"
        );
    }
    // The Scippy engine also links the uses of the name, with the same symbol.
    let optional = symbol_at(&scippy, 0, 19).unwrap();
    assert!(optional.ends_with(" typing/Optional."), "{optional}");
    assert_eq!(symbol_at(&scippy, 4, 9), Some(optional));
    // It links the first member of a module. The engine does not know the kind of the name, so it
    // writes a term.
    let dumps = symbol_at(&scippy, 5, 16).unwrap();
    assert!(dumps.ends_with(" json/dumps."), "{dumps}");
}

#[test]
fn the_scippy_engine_names_a_module_that_is_not_in_the_library_by_its_first_name() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "m.py", "import numpy as np\n\nnp.array(1)\n");
    let (scippy, _) = index(dir.path(), "scippy");
    let module = symbol_at(&scippy, 0, 7).expect("the import names the module");
    assert_eq!(module, "scippy python numpy . numpy/");
    let name = symbol_at(&scippy, 2, 3).expect("the first member names a name");
    assert_eq!(name, "scippy python numpy . numpy/array.");
}
