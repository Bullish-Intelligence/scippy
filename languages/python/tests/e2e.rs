//! End-to-end tests of the Python pack through the whole pipeline.
//!
//! Each fixture is a small project under `tests/fixtures`. The tests index it,
//! parse the index, and check the occurrences against hand-written expectations.
//! Positive expectations live in the fixture sources as `scip test` assertions.
//! `scip test` has no negative assertion, so the tests check absent targets in Rust.
//!
//! The scip CLI steps skip with a message when `scip` is not on PATH.
//! Set `SCIPPY_REQUIRE_SCIP=1` to fail instead of skip.
//! Set `UPDATE_GOLDEN=1` to rewrite the golden snapshots.

use std::fs;
use std::path::Path;

use protobuf::Message;
use scip::types::{Occurrence, SymbolRole};
use scippy_core::{IndexRequest, InputLimits, PreparedWorkspace, Severity, analyze};
use scippy_python::PythonScippyPack;

#[path = "../../../test-support/copy_tree.rs"]
mod copy_tree;
#[path = "../../../test-support/pack_e2e.rs"]
mod harness;
#[path = "../../../test-support/shared_cache.rs"]
mod shared_cache;

use copy_tree::copy_tree;
use harness::{
    Cached, Indexed, check_golden, defined_symbols, fixture, is_definition, lint_problems, run,
    scip,
};

const PREFIX: &str = "scippy python workspace . ";

fn index_at(root: &Path) -> Indexed {
    harness::index_at(&PythonScippyPack, root)
}

fn index_with(request: IndexRequest) -> Indexed {
    harness::index_with(&PythonScippyPack, request)
}

fn index(name: &str) -> Indexed {
    index_at(&fixture(name))
}

/// The index of a fixture, shared by all test processes. See [`harness::shared`].
fn shared(name: &str) -> Cached {
    harness::shared("e2e-python", &PythonScippyPack, name)
}

fn global(rest: &str) -> String {
    format!("{PREFIX}{rest}")
}

fn is_import(o: &Occurrence) -> bool {
    o.symbol_roles & SymbolRole::Import as i32 != 0
}

// ---- the acceptance fixture of the concept document, section 3.2 ----

#[test]
fn an_aliased_import_gives_one_symbol_to_the_definition_the_import_and_the_call() {
    let indexed = index("alias");
    let process = global("src/services/process().");

    // The definition in services.py.
    let definition = indexed.find("src/services.py", "def process", "process");
    assert_eq!(definition.len(), 1);
    assert_eq!(definition[0].symbol, process);
    assert!(is_definition(definition[0]));

    // The import occurrence: `process` in `from services import process as run`.
    let import = indexed.find("src/app.py", "import process as run", "process");
    assert_eq!(import.len(), 1);
    assert_eq!(import[0].symbol, process);
    assert!(is_import(import[0]));
    assert!(!is_definition(import[0]));

    // The call site: `run("hello")`.
    let call = indexed.find("src/app.py", "= run(", "run");
    assert_eq!(call.len(), 1);
    assert_eq!(call[0].symbol, process);
    assert_eq!(call[0].symbol_roles, 0, "a plain reference");

    // The symbol information belongs to services.py.
    let services = indexed.document("src/services.py").unwrap();
    let info = services
        .symbols
        .iter()
        .find(|s| s.symbol == process)
        .expect("symbol information");
    assert_eq!(info.display_name, "process");
    assert_eq!(
        info.kind.enum_value().unwrap(),
        scip::types::symbol_information::Kind::Function
    );
    // The alias name `run` in the import statement gets no occurrence of its own.
    assert!(indexed.find("src/app.py", "as run", "run").is_empty());
    assert_eq!(indexed.report.references_ambiguous, 0);
}

// ---- shadowing, unresolved, ambiguous ----

#[test]
fn a_shadowing_name_never_binds_to_the_outer_definition() {
    let indexed = shared("shadow");
    let outer = global("outer/process().");
    // `process` in other.py resolves to other.py, never to outer.py.
    assert_eq!(
        indexed.symbols_of("other.py", "return process(3)", "process"),
        [global("other/process().")]
    );
    assert!(!indexed.has_symbol("other.py", &outer));
    // The module-level call in outer.py reaches the outer function.
    assert_eq!(
        indexed.symbols_of("outer.py", "return process(2)", "process"),
        [outer.as_str()]
    );
    // A local variable shadows the function: the engine drops the shadowed path.
    assert_eq!(
        indexed.symbols_of(
            "outer.py",
            "return process\n#          ^^^^^^^ reference local 0",
            "process"
        ),
        ["local 0"]
    );
    // A parameter shadows the function through precedence. The outer function is never the target.
    assert_eq!(
        indexed.symbols_of("outer.py", "(process)\n    return process", "process"),
        [global("outer/local_shadow().(process)")]
    );
}

#[test]
fn unresolved_names_get_no_target() {
    let indexed = index("unresolved");
    // `thing` comes from a module that does not exist: it lies outside the project. A decoy
    // defines the same name.
    assert_eq!(
        indexed.symbols_of("missing.py", "= thing(1)", "thing"),
        ["scippy python nothing_here . nothing_here/thing."]
    );
    assert!(!indexed.has_symbol("missing.py", &global("decoy/thing().")));
    // A name that nobody defines.
    assert!(
        indexed
            .find("missing.py", "unknown_name(2)", "unknown_name")
            .is_empty()
    );
    assert_eq!(indexed.report.references_unresolved, 1);
}

#[test]
fn ambiguous_names_get_no_target() {
    let indexed = index("ambiguous");
    // `f` is imported from a in one branch and from b in the other.
    assert!(indexed.find("c.py", "value = f()", "f").is_empty());
    assert_eq!(indexed.report.references_ambiguous, 1);
    // Each import site still resolves to its own definition.
    assert_eq!(
        indexed.symbols_of("c.py", "from a import f", "f"),
        [global("a/f().")]
    );
}

// ---- the nearest binding ----

#[test]
fn a_plain_name_prefers_its_nearest_binding() {
    let indexed = index("flow");
    // `self` is the parameter. The class that the value comes from is not a second target.
    assert_eq!(
        indexed.symbols_of("flow.py", "self.v = v", "self"),
        [global("flow/Child#__init__().(self)")]
    );
    // `v` is the parameter. The field that it feeds is not a second target.
    assert_eq!(
        indexed.symbols_of("flow.py", "self.v = v", "v"),
        [global("flow/Child#__init__().(v)")]
    );
    // `x = make(); x` is the local `x`, not the function that made the value.
    assert_eq!(indexed.symbols_of("flow.py", "return x", "x"), ["local 0"]);
    // `self.v` is the field, not the parameter that the field takes its value from.
    assert_eq!(
        indexed.symbols_of("flow.py", "self.w = self.v", "v"),
        [global("flow/Child#v.")]
    );
    assert_eq!(
        indexed.symbols_of("flow.py", "return self.w", "w"),
        [global("flow/Child#w.")]
    );
}

#[test]
fn a_real_ambiguity_survives_the_nearest_binding_rule() {
    let indexed = index("flow");
    // `f` is imported from lib in one branch and defined in flow.py in the other.
    // Each binding is direct, so both stay and the reference has no target.
    assert!(indexed.find("flow.py", "value = f()", "f").is_empty());
    assert_eq!(indexed.report.references_ambiguous, 1);
    // The conditional import of the `ambiguous` fixture stays ambiguous too.
    let indexed = index("ambiguous");
    assert_eq!(indexed.report.references_ambiguous, 1);
}

// ---- the pack policy: plain names and class scope ----

#[test]
fn a_plain_name_never_targets_an_instance_field() {
    let indexed = index("fields");
    let state_id = global("fields/State#id.");
    let param_id = global("fields/State#__init__().(id)");
    // Without the policy, `id` reaches the parameter and the field `State#id`. It is the parameter.
    assert_eq!(
        indexed.symbols_of("fields.py", "print(id)", "id"),
        [param_id.as_str()]
    );
    assert_eq!(
        indexed.symbols_of("fields.py", "assert id,", "id"),
        [param_id.as_str()]
    );
    assert_eq!(
        indexed.symbols_of("fields.py", "id or \"main\"", "id"),
        [param_id.as_str()]
    );
    // `self.id` is a member reference. It still resolves to the field.
    assert_eq!(
        indexed.symbols_of("fields.py", "return self.id", "id"),
        [state_id]
    );
    assert_eq!(indexed.report.references_ambiguous, 0);
    // A method does not see the class body. The module name `limit` comes after the class.
    // The engine now lets that module-level name shadow the class variable on its own,
    // so the pack has nothing to refuse here.
    assert_eq!(
        indexed.symbols_of("fields.py", "print(limit)", "limit"),
        [global("fields/limit.")]
    );
}

#[test]
fn a_class_body_name_resolves_in_the_class_body_and_not_in_a_method() {
    let indexed = index("fields");
    // The class body binds `count`. The body reads it as a plain name.
    assert_eq!(
        indexed.symbols_of("fields.py", "label = count", "count"),
        [global("fields/State#count.")]
    );
    // A method does not see the class body. `print(count)` has no target in Python.
    assert!(
        indexed
            .find("fields.py", "print(count)", "count")
            .is_empty()
    );
    // The scope model of the rules does not reach the class body from a method, so the pack has
    // no end to refuse. The reference is unresolved for the rules, not for the pack.
    assert_eq!(
        indexed.report.unresolved_reasons.get("not-targetable"),
        None
    );
}

#[test]
fn a_member_reference_never_names_a_local_variable() {
    let indexed = index("members");
    let field = global("members/Options#cache_dir.");
    // `cache_dir = self.options.cache_dir`: the value flows into the local `cache_dir`.
    // The member reference still names the field, with no second end.
    assert_eq!(
        indexed.symbols_of("members.py", "= self.options.cache_dir", "cache_dir"),
        [field.as_str()]
    );
    assert_eq!(indexed.report.references_ambiguous, 0);
    // The local variable keeps its own reference.
    let local = indexed.symbols_of("members.py", "        cache_dir = self", "cache_dir");
    assert_eq!(local.len(), 1);
    assert!(local[0].starts_with("local "), "{local:?}");
    assert_eq!(
        indexed.symbols_of("members.py", "return cache_dir", "cache_dir"),
        local
    );
    // A class that a function holds has a real attribute. The member reference reaches it.
    let depth = indexed.symbols_of("members.py", "return item.depth", "depth");
    assert_eq!(depth.len(), 1, "{depth:?}");
    assert!(depth[0].starts_with("local "), "{depth:?}");
    let cache = indexed.symbols_of("members.py", "item.cache_dir", "cache_dir");
    assert_eq!(cache.len(), 1, "{cache:?}");
    assert!(cache[0].starts_with("local "), "{cache:?}");
}

// ---- modules ----

/// The occurrences of a document that carry `symbol`, as `(line, start, end, roles)`.
fn module_sites(indexed: &Cached, path: &str, symbol: &str) -> Vec<(i32, i32, i32, i32)> {
    indexed
        .document(path)
        .unwrap()
        .occurrences
        .iter()
        .filter(|o| o.symbol == symbol)
        .map(|o| match &o.typed_range {
            Some(scip::types::occurrence::Typed_range::SingleLineRange(r)) => {
                (r.line, r.start_character, r.end_character, o.symbol_roles)
            }
            other => panic!("unexpected range {other:?}"),
        })
        .collect()
}

#[test]
fn every_document_defines_its_module_at_the_start() {
    let indexed = shared("modules");
    let definition = SymbolRole::Definition as i32;
    for (path, module) in [
        ("app.py", "app/"),
        ("lib/__init__.py", "lib/"),
        ("lib/util.py", "lib/util/"),
        ("lib/sub/__init__.py", "lib/sub/"),
        ("lib/sub/leaf.py", "lib/sub/leaf/"),
    ] {
        // An empty range at line 0, column 0, with the definition role.
        let sites = module_sites(&indexed, path, &global(module));
        assert!(sites.contains(&(0, 0, 0, definition)), "{path}: {sites:?}");
        let info = indexed
            .document(path)
            .unwrap()
            .symbols
            .iter()
            .find(|s| s.symbol == global(module))
            .unwrap_or_else(|| panic!("{path}: no symbol information"));
        assert_eq!(
            info.kind.enum_value().unwrap(),
            scip::types::symbol_information::Kind::Module
        );
        assert_eq!(
            info.display_name,
            module.trim_end_matches('/').rsplit('/').next().unwrap()
        );
    }
    // An empty module file has a definition too.
    assert_eq!(
        indexed
            .document("lib/sub/__init__.py")
            .unwrap()
            .occurrences
            .len(),
        1
    );
}

#[test]
fn module_names_in_imports_and_in_attribute_chains_get_occurrences() {
    let indexed = index("modules");
    let (import, none) = (SymbolRole::Import as i32, 0);
    // The site of `word` in the first `context` of a file, as `(line, start, end)` with 0-based lines.
    let site = |path: &str, context: &str, word: &str| {
        let (line, column) = indexed.locate(path, context, word);
        (line - 1, column, column + word.len() as i32)
    };
    let with = |(line, start, end): (i32, i32, i32), role| (line, start, end, role);
    let util = module_sites(&indexed, "app.py", &global("lib/util/"));
    // `import lib.util as u`: the names of the path and the alias are import occurrences.
    assert!(util.contains(&with(
        site("app.py", "import lib.util as u", "util"),
        import
    )));
    assert!(util.contains(&with(site("app.py", "as u", "u"), import)));
    // `from lib import util`: the name `util` is a module.
    assert!(util.contains(&with(
        site("app.py", "from lib import util", "util"),
        import
    )));
    // `lib.util.VALUE`: the module name is a plain reference, and so is the alias in `u.VALUE`.
    assert!(util.contains(&with(site("app.py", "a = lib.util.VALUE", "util"), none)));
    assert!(util.contains(&with(site("app.py", "b = u.VALUE", "u"), none)));
    // The relative import `from . import util` in the package file.
    assert_eq!(
        module_sites(&indexed, "lib/__init__.py", &global("lib/util/")),
        [with(
            site("lib/__init__.py", "from . import util", "util"),
            import
        )]
    );
    // Each name of a dotted import path names its own module.
    for (module, word) in [("lib/sub/", "sub"), ("lib/sub/leaf/", "leaf")] {
        let sites = module_sites(&indexed, "deep.py", &global(module));
        assert_eq!(
            sites[0],
            with(site("deep.py", "import lib.sub.leaf", word), import)
        );
    }
    assert_eq!(indexed.report.references_ambiguous, 0);
}

#[test]
fn a_module_with_leading_blank_lines_still_defines_at_the_start() {
    let dir = tempfile::tempdir().unwrap();
    // The module node of the first file starts after the blank lines. The definition does not.
    fs::write(dir.path().join("m.py"), "\n\n\nx = 1\n").unwrap();
    fs::write(dir.path().join("n.py"), "\n\nimport m\ny = m.x\n").unwrap();
    fs::write(dir.path().join("empty.py"), "").unwrap();
    let indexed = index_at(dir.path());
    let definition = SymbolRole::Definition as i32;
    assert!(module_sites(&indexed, "m.py", &global("m/")).contains(&(0, 0, 0, definition)));
    assert!(module_sites(&indexed, "empty.py", &global("empty/")).contains(&(0, 0, 0, definition)));
    assert_eq!(indexed.symbols_of("n.py", "import m", "m"), [global("m/")]);
    assert_eq!(indexed.symbols_of("n.py", "y = m.x", "m"), [global("m/")]);
    assert_eq!(indexed.symbols_of("n.py", "y = m.x", "x"), [global("m/x.")]);
}

#[test]
fn a_package_file_at_the_project_root_has_no_module_symbol() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("__init__.py"), "x = 1\n").unwrap();
    let indexed = index_at(dir.path());
    let document = indexed.document("__init__.py").unwrap();
    assert_eq!(document.occurrences.len(), 1, "only the variable `x`");
    assert_eq!(document.symbols.len(), 1);
}

#[test]
fn a_module_does_not_make_a_name_ambiguous() {
    // `from pkg import helper` crosses the module `pkg`. The module is not a value.
    let indexed = index("packages");
    assert_eq!(
        indexed.symbols_of("lib/main.py", "x = helper()", "helper"),
        [global("lib/pkg/core/helper().")]
    );
    assert_eq!(
        indexed.symbols_of("lib/main.py", "from pkg import", "pkg"),
        [global("lib/pkg/")]
    );
    assert_eq!(
        indexed.symbols_of("lib/main.py", "from pkg.core import", "core"),
        [global("lib/pkg/core/")]
    );
    assert_eq!(indexed.report.references_ambiguous, 0);
}

// ---- override relationships ----

/// The `is_implementation` targets of a symbol, from its symbol information.
fn implements(indexed: &Cached, path: &str, symbol: &str) -> Vec<String> {
    let info = indexed
        .document(path)
        .unwrap()
        .symbols
        .iter()
        .find(|s| s.symbol == symbol)
        .unwrap_or_else(|| panic!("no symbol information for {symbol}"));
    for relationship in &info.relationships {
        assert!(relationship.is_implementation);
        assert!(!relationship.is_reference);
        assert!(!relationship.is_type_definition);
        assert!(!relationship.is_definition);
    }
    info.relationships
        .iter()
        .map(|r| r.symbol.clone())
        .collect()
}

#[test]
fn an_override_implements_the_method_that_it_shadows() {
    let indexed = shared("overrides");
    let at = |symbol: &str| implements(&indexed, "child.py", &global(symbol));
    // The base class comes through an alias in the import: `Child(Root)`.
    assert_eq!(at("child/Child#run()."), [global("base/Base#run().")]);
    // The nearest class that has the method wins. `Grand.run` shadows `Child.run`.
    assert_eq!(at("child/Grand#run()."), [global("child/Child#run().")]);
    // `Child` has no `stop`, so `Grand.stop` shadows the method of `Base`, two levels up.
    assert_eq!(at("child/Grand#stop()."), [global("base/Base#stop().")]);
    // A qualified base class: `Qualified(base.Base)`.
    assert_eq!(at("child/Qualified#keep()."), [global("base/Base#keep().")]);
    // Two base classes give one relationship on each branch, in symbol order.
    assert_eq!(
        at("child/Several#spin()."),
        [global("base/Left#spin()."), global("base/Right#spin().")]
    );
    // A method that no base class has gets none.
    assert!(at("child/Child#extra().").is_empty());
    // The same name in an unrelated class, in a builtin base class, and in an unresolved base.
    assert!(at("child/Unrelated#run().").is_empty());
    assert!(at("child/Failure#__str__().").is_empty());
    assert!(at("child/Missing#run().").is_empty());
    // The base methods carry no relationship.
    assert!(implements(&indexed, "base.py", &global("base/Base#run().")).is_empty());
}

#[test]
fn an_override_may_implement_a_method_of_a_later_document() {
    // `a_child.py` sorts before `z_base.py`, and the base class lives in `z_base.py`.
    let indexed = shared("overrides_later");
    let paths: Vec<&str> = indexed
        .index
        .documents
        .iter()
        .map(|d| d.relative_path.as_str())
        .collect();
    assert_eq!(paths, ["a_child.py", "z_base.py"]);
    assert_eq!(
        implements(&indexed, "a_child.py", &global("a_child/Child#run().")),
        [global("z_base/Base#run().")]
    );
    let base = indexed.document("z_base.py").unwrap();
    assert!(
        base.symbols
            .iter()
            .any(|s| s.symbol == global("z_base/Base#run()."))
    );
}

// ---- stub modules ----

#[test]
fn a_typing_name_resolves_to_the_symbol_of_the_stub() {
    let indexed = index("stubs");
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(at("import Any,", "Any"), [stdlib("typing/Any.")]);
    assert_eq!(at("index: Dict[str, Any]", "Any"), [stdlib("typing/Any.")]);
    // The import of a name without a class has the stub variable as its target.
    assert_eq!(
        at("List, Optional", "Optional"),
        [stdlib("typing/Optional.")]
    );
    // `List` and `Dict` are names of `typing`, and not the builtin classes.
    assert_eq!(at("Dict, List,", "Dict"), [stdlib("typing/Dict.")]);
    assert_eq!(at("Dict, List,", "List"), [stdlib("typing/List.")]);
    assert_eq!(at("rows: List[int]", "List"), [stdlib("typing/List.")]);
    assert_eq!(at("index: Dict[str", "Dict"), [stdlib("typing/Dict.")]);
    // The import binding and the stub definition make one target, with the import role.
    for (context, word) in [("Dict, List,", "List"), ("import Any,", "Any")] {
        let found = indexed.find("use.py", context, word);
        assert_eq!(found.len(), 1);
        assert!(found[0].symbol_roles & SymbolRole::Import as i32 != 0);
    }
    // A dotted use goes through the module of the stub.
    assert_eq!(at("import typing", "typing"), [stdlib("typing/")]);
    assert_eq!(at("-> typing.List", "typing"), [stdlib("typing/")]);
    assert_eq!(at("-> typing.List", "List"), [stdlib("typing/List.")]);
    assert_eq!(indexed.report.references_ambiguous, 0);
    assert_eq!(indexed.report.references_unresolved, 0);

    // The index lists the external symbols once each.
    let externals: Vec<&str> = indexed
        .index
        .external_symbols
        .iter()
        .map(|e| e.symbol.as_str())
        .collect();
    for wanted in [
        stdlib("typing/"),
        stdlib("typing/Any."),
        stdlib("typing/Optional."),
        stdlib("typing/List."),
        stdlib("typing/Dict."),
    ] {
        assert_eq!(externals.iter().filter(|s| **s == wanted).count(), 1);
    }
    // No document holds the symbols of the standard library.
    assert!(
        indexed
            .document("use.py")
            .unwrap()
            .symbols
            .iter()
            .all(|s| !s.symbol.contains("python-stdlib"))
    );
}

// ---- parameters as global symbols ----

#[test]
fn a_parameter_of_a_global_function_has_a_global_symbol() {
    let indexed = shared("params");
    let at = |context, word| indexed.symbols_of("lib.py", context, word);
    let found = indexed.find("lib.py", "def make(width", "width");
    assert_eq!(found.len(), 1);
    assert!(is_definition(found[0]));
    assert_eq!(found[0].symbol, global("lib/make().(width)"));
    assert_eq!(at("Box(width)", "width"), [global("lib/make().(width)")]);
    // `self` and `cls` are parameters too.
    assert_eq!(
        at("(self, size, label", "self"),
        [global("lib/Box#__init__().(self)")]
    );
    assert_eq!(at("(cls, label)", "cls"), [global("lib/Box#unit().(cls)")]);
    assert_eq!(at("cls(label)", "cls"), [global("lib/Box#unit().(cls)")]);
    // A variable that rebinds a parameter is that parameter.
    let rebound = global("lib/Box#resize().(size)");
    assert_eq!(at("size = max", "size"), [rebound.as_str()]);
    assert_eq!(at("max(size", "size"), [rebound.as_str()]);
    assert_eq!(at("return size", "size"), [rebound.as_str()]);
    assert!(is_definition(
        indexed.find("lib.py", "size = max", "size")[0]
    ));
    // A function inside a function is out of reach of other documents. Its parameter is local.
    let inner = at("def inner(b", "b");
    assert!(inner[0].starts_with("local "), "{inner:?}");
    assert_eq!(at("return b", "b"), inner);
    // The parameter of the outer function stays global.
    assert_eq!(at("inner(a)", "a"), [global("lib/outer().(a)")]);
    // A parameter has the parameter kind.
    use scip::types::symbol_information::Kind;
    let info = indexed
        .document("lib.py")
        .unwrap()
        .symbols
        .iter()
        .find(|s| s.symbol == global("lib/make().(width)"))
        .unwrap();
    assert_eq!(info.kind.enum_value().unwrap(), Kind::Parameter);
    assert_eq!(info.display_name, "width");
}

#[test]
fn a_keyword_argument_names_the_parameter_in_another_document() {
    let indexed = index("params");
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(
        at("Box(size=1", "size"),
        [global("lib/Box#__init__().(size)")]
    );
    assert_eq!(
        at("label=\"a\"", "label"),
        [global("lib/Box#__init__().(label)")]
    );
    assert_eq!(
        at("resize(size=2", "size"),
        [global("lib/Box#resize().(size)")]
    );
    assert_eq!(
        at("force=True", "force"),
        [global("lib/Box#resize().(force)")]
    );
    assert_eq!(at("make(width", "width"), [global("lib/make().(width)")]);
    assert_eq!(at("height=2", "height"), [global("lib/make().(height)")]);
    assert_eq!(
        at("unit(label", "label"),
        [global("lib/Box#unit().(label)")]
    );
    // The default value of the parameter is a name that the callee holds. It is not a target.
    assert_eq!(
        at("build(width", "width"),
        [global("lib/Spec#build().(width)")]
    );
    assert_eq!(at("depth=2", "depth"), [global("lib/Spec#build().(depth)")]);
    assert_eq!(indexed.report.references_ambiguous, 0);
}

#[test]
fn a_keyword_argument_names_a_field_of_a_synthesized_init() {
    let indexed = shared("synth");
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(at("Point(x=1", "x"), [global("lib/Point#x.")]);
    assert_eq!(at("y=2", "y"), [global("lib/Point#y.")]);
    assert_eq!(at("Sig(name", "name"), [global("lib/Sig#name.")]);
    assert_eq!(at("args=[]", "args"), [global("lib/Sig#args.")]);
    // No keyword argument names `*args` or `**kwargs`.
    assert!(at("wrap(args", "args").is_empty());
}

#[test]
fn a_keyword_argument_names_a_field_of_a_model_class_or_a_typeddict() {
    let indexed = shared("synth");
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(at("Model(title", "title"), [global("lib/Model#title.")]);
    // A model class takes the fields of its model base classes.
    assert_eq!(
        at("Grandchild(title", "title"),
        [global("lib/Model#title.")]
    );
    assert_eq!(at("extra=1", "extra"), [global("lib/Child#extra.")]);
    assert_eq!(at("deep=True", "deep"), [global("lib/Grandchild#deep.")]);
    // A call of a generic class names the fields of the class.
    assert_eq!(at("Item[int](value", "value"), [global("lib/Item#value.")]);
    assert_eq!(at("Opts(quiet", "quiet"), [global("lib/Opts#quiet.")]);
    assert_eq!(at("MoreOpts(quiet", "quiet"), [global("lib/Opts#quiet.")]);
    assert_eq!(at("level=1", "level"), [global("lib/MoreOpts#level.")]);
    // A class that derives from a class that is no model class takes no field.
    assert!(at("NotModel(own", "own").is_empty());
}

#[test]
fn keywords_of_models_read_inherited_fields_aliases_and_collectors() {
    let lib = "\
from dataclasses import dataclass
from typing import Generic, TypeVar

T = TypeVar(\"T\")


@dataclass
class Base:
    size: int


class Derived(Base):
    pass


@dataclass
class Box(Generic[T]):
    value: T

    def get(self) -> int:
        return 1


class Collects:
    other: int

    def __init__(self, **kwargs):
        pass
";
    let text = "\
from lib import Box, Collects, Derived as Alias


Alias(size=1)
Box[int](value=1).get()
Collects(other=1)
";
    let (_scratch, indexed) = index_files(&[("lib.py", lib), ("use.py", text)]);
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(at("Alias(size", "size"), [global("lib/Base#size.")]);
    assert_eq!(at("Box[int](value", "value"), [global("lib/Box#value.")]);
    assert_eq!(at(".get()", "get"), [global("lib/Box#get().")]);
    // The constructor collects the keyword, so it names no field.
    assert!(at("Collects(other", "other").is_empty());
}

#[test]
fn super_in_a_static_method_is_not_the_receiver() {
    let indexed = index("receivers");
    let found = indexed.symbols_of("a.py", "def no_super():\n        return super().x", "x");
    // The function has no parameter that `super()` can take as the object, so the order of the class does not choose `Right#x`. The two
    // unrelated owners stay a union.
    assert_eq!(found, [global("a/Left#x."), global("a/Right#x.")]);
}

#[test]
fn super_follows_the_order_when_the_call_has_a_receiver_or_names_one() {
    let text = "\
class Left:
    x: int = 1


class Right:
    x: int = 2


class Both(Right, Left):
    def method(self):
        return super().x

    @classmethod
    def klass(cls):
        return super().x

    @staticmethod
    def named():
        return super(Both, Both).x

    def nested(self):
        return lambda: super().x

    if DEBUG:
        def traced(self):
            return super().x


class One(Left):
    @staticmethod
    def alone():
        return super().x
";
    let (_scratch, indexed) = index_files(&[("a.py", text)]);
    let at = |context| indexed.symbols_of("a.py", context, "x");
    let right = [global("a/Right#x.")];
    assert_eq!(at("def method(self):\n        return super().x"), right);
    assert_eq!(at("def klass(cls):\n        return super().x"), right);
    assert_eq!(at("super(Both, Both).x"), right);
    assert_eq!(at("lambda: super().x"), right);
    // A method under `if` has no declared receiver, but it has an object all the same.
    assert_eq!(at("def traced(self):\n            return super().x"), right);
    assert_eq!(
        at("def alone():\n        return super().x"),
        [global("a/Left#x.")]
    );
}

#[test]
fn a_reference_that_needs_a_failed_order_is_competing_and_makes_the_analysis_inexact() {
    use scippy_model::{AmbiguityKind, Outcome, Snapshot, Target};
    let ambiguities = |snapshot: &Snapshot, part: &str| {
        let named = |target: &Target| match target {
            Target::Entity(id) => snapshot.entities[id.0 as usize].symbol.contains(part),
            Target::Outside(_) => false,
        };
        let references = snapshot.files.iter().flat_map(|f| &f.references);
        let found = references.filter_map(|r| match &r.outcome {
            Outcome::Ambiguous {
                candidates,
                kind,
                unordered,
            } if candidates.iter().any(named) => Some((*kind, *unordered)),
            _ => None,
        });
        found.collect::<Vec<_>>()
    };
    let result = analysis_of("inconsistent_hierarchy");
    // `Z.run` is the one reference that needs the order of `Z`.
    assert_eq!(
        ambiguities(result.snapshot(), "classes/X#m()."),
        [(AmbiguityKind::Competing, true)]
    );
    assert!(!result.snapshot().analysis_exact());
    // A union and a competing reference of a consistent hierarchy keep the analysis exact.
    let exact = analysis_of("unions");
    assert!(exact.snapshot().analysis_exact());
    assert!(ambiguities(exact.snapshot(), "").contains(&(AmbiguityKind::Union, false)));
}

#[test]
fn a_member_of_a_builtin_class_has_a_symbol() {
    let indexed = index("builtins");
    assert_eq!(
        indexed.symbols_of("use.py", "str.join(", "join"),
        [builtin("str#join().")]
    );
}

#[test]
fn literals_annotations_and_calls_give_values_of_builtin_classes() {
    let text = "\
def use(names: list[str], **rest: int):
    for name in names:
        name.strip()
    rest.items()
    joined = \",\".join(names)
    empty = []
    empty.append(joined)
    set(names).add(joined)
    (1).real
    names[1:].count(joined)
    {}.setdefault(joined, [])
";
    let (_scratch, indexed) = index_files(&[("m.py", text)]);
    let at = |context, word| indexed.symbols_of("m.py", context, word);
    assert_eq!(at("name.strip", "strip"), [builtin("str#strip().")]);
    assert_eq!(at("rest.items", "items"), [builtin("dict#items().")]);
    assert_eq!(at(".join(names)", "join"), [builtin("str#join().")]);
    assert_eq!(at("empty.append", "append"), [builtin("list#append().")]);
    assert_eq!(at(".add(", "add"), [builtin("set#add().")]);
    assert_eq!(at("(1).real", "real"), [builtin("int#real().")]);
    // A part of a list is a list, not one of its elements.
    assert_eq!(at("[1:].count", "count"), [builtin("list#count().")]);
    // What typeshed declares only on a class of `typing` is in the data too.
    assert_eq!(
        at("{}.setdefault", "setdefault"),
        [builtin("dict#setdefault().")]
    );
}

#[test]
fn a_global_name_resolves_to_the_module_binding() {
    let indexed = shared("synth");
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    let count = global("use/count.");
    assert_eq!(at("global count", "count"), [count.as_str()]);
    assert_eq!(at("count + 1", "count"), [count.as_str()]);
    assert_eq!(at("return count", "count"), [count.as_str()]);
    // The assignment is a reference to the module binding as well.
    let found = indexed.find("use.py", "    count = count", "count");
    assert!(found.iter().any(|o| o.symbol == count && !is_definition(o)));
}

// ---- type parameters, type aliases, assignment expressions, and many-dot imports ----

#[test]
fn a_type_parameter_binds_in_its_own_scope() {
    let indexed = shared("syntax");
    let at = |context, word| indexed.find("generic.py", context, word);
    let declared = at("class Box[T", "T");
    assert_eq!(declared.len(), 1);
    assert!(is_definition(declared[0]));
    let own = declared[0].symbol.clone();
    assert!(
        own.starts_with("local "),
        "a type parameter is local: {own}"
    );
    // The type parameter wins over the module variable `T` in the class, in a method, and in
    // a function with its own type parameter.
    assert_eq!(at("item: T", "T")[0].symbol, own);
    assert_eq!(at("-> T:\n        return self", "T")[0].symbol, own);
    let function = at("first[T", "T")[0].symbol.clone();
    assert_ne!(function, own);
    assert_eq!(at("list[T]", "T")[0].symbol, function);
    assert_eq!(at("-> T:\n    return items", "T")[0].symbol, function);
    let alias = at("Pair[T", "T")[0].symbol.clone();
    assert_eq!(at("tuple[T, T]", "T")[0].symbol, alias);
    // A name outside every type parameter list still resolves to the module variable.
    assert_eq!(at("n: T", "T")[0].symbol, global("generic/T."));
    // The bound is an ordinary reference.
    assert_eq!(
        at("T: BaseModel", "BaseModel")[0].symbol,
        global("generic/BaseModel#")
    );
}

#[test]
fn a_type_alias_is_a_definition() {
    let indexed = shared("syntax");
    let at = |context, word| indexed.find("generic.py", context, word);
    let defined = at("type Alias", "Alias");
    assert_eq!(defined.len(), 1);
    assert!(is_definition(defined[0]));
    assert_eq!(defined[0].symbol, global("generic/Alias."));
    assert_eq!(at("a: Alias", "Alias")[0].symbol, global("generic/Alias."));
    assert_eq!(at("p: Pair", "Pair")[0].symbol, global("generic/Pair."));
}

#[test]
fn a_match_statement_binds_captures_and_references_its_names() {
    let indexed = shared("syntax");
    let at = |context: &str, word: &str| indexed.find("match.py", context, word);
    let symbol = |context: &str, word: &str| {
        let found = at(context, word);
        assert!(!found.is_empty(), "no occurrence of {word} in {context}");
        found[0].symbol.clone()
    };
    // A case body and the subject resolve as normal code.
    assert_eq!(
        symbol("match helper(event", "helper"),
        global("match/helper().")
    );
    assert_eq!(
        symbol("return color", "color"),
        global("match/handle().(color)")
    );
    // A class pattern references the class. Its keyword names reference the fields.
    assert_eq!(symbol("case Point(x=0", "Point"), global("match/Point#"));
    assert_eq!(symbol("(x=0", "x"), global("match/Point#x."));
    assert_eq!(symbol(", y=", "y"), global("match/Point#y."));
    // A value pattern references the member.
    assert_eq!(symbol("case Color.RED", "Color"), global("match/Color#"));
    assert_eq!(symbol("Color.RED", "RED"), global("match/Color#RED."));
    // A capture, a splat, and an `as` name bind in the function. A guard and a body use them.
    let bound = |context, word| {
        let found = at(context, word);
        assert!(!found.is_empty(), "no occurrence of {word} in {context}");
        let occurrence = found[0];
        assert!(is_definition(occurrence), "{word} is a definition");
        occurrence.symbol.clone()
    };
    assert_eq!(symbol("if yy >", "yy"), bound("y=yy", "yy"));
    assert_eq!(symbol("helper(yy", "yy"), bound("y=yy", "yy"));
    assert_eq!(symbol("helper(first", "first"), bound("[first", "first"));
    assert_eq!(symbol("rest\n", "rest"), bound("*rest", "rest"));
    assert_eq!(symbol("return val,", "val"), bound("\"k\": val", "val"));
    assert_eq!(symbol("val, extra", "extra"), bound("**extra", "extra"));
    assert_eq!(symbol("return shape", "shape"), bound("as shape", "shape"));
    assert_eq!(
        symbol("return captured", "captured"),
        bound("case captured", "captured")
    );
    // A name that a case binds stays visible after the match statement.
    assert_eq!(
        symbol("return left, right", "left"),
        bound("[left, right]", "left")
    );
    // The wildcard binds nothing.
    assert!(at("case _:", "_").is_empty());
}

#[test]
fn binding_forms_bind_the_right_token() {
    // The tests check columns, not only lines: `x` and `a` sit on one line in a class pattern.
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("forms.py"),
        "from dataclasses import dataclass


@dataclass
class P:
    x: int
    y: int


def pattern(p):
    match p:
        case P(x=a, y=y):
            return a + y
    return 0


def star(text):
    *words, last = text.split(' ')
    words = [w for w in words]
    return words, last


def star_loop(rows):
    for head, *tail in rows:
        print(tail)


def pair(factory):
    with factory() as (left, right):
        left.read(right)
    with factory() as [one, [two, *rest]]:
        print(one, two, rest)


def attempt(path):
    try:
        data = open(path)
    except OSError:
        data = None
    else:
        print(data)
    return data


def store(item, value):
    item.kind = value
",
    )
    .unwrap();
    let indexed = index_at(dir.path());
    let at = |context: &str, word: &str| indexed.find("forms.py", context, word);
    let one = |context: &str, word: &str| {
        let found = at(context, word);
        assert_eq!(found.len(), 1, "{word} in {context}: {found:?}");
        found[0].symbol.clone()
    };
    let defines = |context: &str, word: &str| {
        let found = at(context, word);
        assert!(
            found.iter().any(|o| is_definition(o)),
            "{word} in {context} is no definition"
        );
        found[0].symbol.clone()
    };
    // A class pattern: the key `x` references the field. The capture `a` is the definition.
    assert_eq!(one("P(x=a", "x"), global("forms/P#x."));
    assert_eq!(one(", y", "y"), global("forms/P#y."));
    assert!(!is_definition(at("P(x=a", "x")[0]));
    assert_eq!(one("return a +", "a"), defines("x=a", "a"));
    assert_eq!(one("+ y\n", "y"), defines("y=y)", "y"));
    assert_ne!(one("+ y\n", "y"), global("forms/P#y."));
    // A star target binds. The comprehension reads the star target, the later rebind is another one.
    assert_eq!(
        one("[w for w in words", "words"),
        defines("*words", "words")
    );
    assert_eq!(one("return words", "words"), defines("words = [w", "words"));
    assert_eq!(one("words, last", "last"), defines(", last =", "last"));
    assert_eq!(one("print(tail", "tail"), defines("*tail", "tail"));
    // A tuple or list target of `with` binds each name, also in a nested list and after a star.
    assert_eq!(one("left.read", "left"), defines("(left", "left"));
    assert_eq!(one("read(right", "right"), defines("right)", "right"));
    assert_eq!(one("print(one", "one"), defines("[one", "one"));
    assert_eq!(one(", two,", "two"), defines("[two", "two"));
    assert_eq!(one("two, rest", "rest"), defines("*rest", "rest"));
    // A name that the `try` body binds is visible in `else`.
    assert_eq!(one("print(data", "data"), defines("data = open", "data"));
    // A store to an attribute of an unknown receiver names no other symbol.
    assert!(
        at("item.kind", "kind")
            .iter()
            .all(|o| o.symbol != global("forms/store().(value)"))
    );
}

#[test]
fn a_relative_import_with_three_dots_resolves() {
    let indexed = shared("syntax");
    let at = |context, word| indexed.find("pkg/sub/deep/mod.py", context, word);
    let limit = global("pkg/top/LIMIT.");
    assert!(
        at("import LIMIT", "LIMIT")
            .iter()
            .any(|o| o.symbol == limit)
    );
    assert!(at("print(LIMIT", "LIMIT").iter().any(|o| o.symbol == limit));
}

// ---- attribute assignment targets ----

#[test]
fn an_assignment_to_a_self_attribute_is_one_definition() {
    let indexed = index("assign");
    // `self.size = 3` declares `Child#size`. The receiver also reaches `Base#size`.
    // The token is the declaration, so the reference does not turn ambiguous.
    let found = indexed.find("child.py", "self.size = 3", "size");
    assert_eq!(found.len(), 1);
    assert!(is_definition(found[0]));
    assert_eq!(found[0].symbol, global("child/Child#size."));
    // Two assignments in one class give one entity with two definitions.
    let found = indexed.find("base.py", "self.size = 1", "size");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].symbol, global("base/Base#size."));
    assert_eq!(indexed.report.references_ambiguous, 0);
}

#[test]
fn an_assignment_to_an_attribute_of_another_value_is_a_reference() {
    let indexed = shared("assign");
    let at = |context, word| indexed.find("child.py", context, word);
    // The receiver decides the target: the field of the class of the value.
    let child = at("item.size = 5", "size");
    assert_eq!(child.len(), 1);
    assert_eq!(child[0].symbol, global("child/Child#size."));
    assert!(!is_definition(child[0]));
    let base = at("other.size = 7", "size");
    assert_eq!(base.len(), 1);
    assert_eq!(base[0].symbol, global("base/Base#size."));
    assert!(!is_definition(base[0]));
    assert_eq!(
        at("item.extra = 6", "extra")[0].symbol,
        global("child/Child#extra.")
    );
    // An attribute that no class declares has no target.
    assert!(at("item.fresh = 8", "fresh").is_empty());
}

#[test]
fn a_variable_or_a_field_that_rebinds_a_member_shares_its_symbol() {
    use scip::types::symbol_information::Kind;
    let text = "\
class Future:
    pass


Future = Future


class Box:
    def plain(self):
        return 1

    def __init__(self, v):
        self.plain = v


def make():
    return 1


make = make
";
    let (_scratch, indexed) = index_files(&[("m.py", text)]);
    let class = global("m/Future#");
    let method = global("m/Box#plain().");
    let function = global("m/make().");
    // The variable and the class share one symbol, and the symbol keeps the kind of the class.
    assert_eq!(
        indexed.symbols_of("m.py", "Future = Future", "Future"),
        [class.as_str()]
    );
    assert_eq!(
        indexed.symbols_of("m.py", "class Future", "Future"),
        [class.as_str()]
    );
    assert_eq!(
        indexed.symbols_of("m.py", "make = make", "make"),
        [function.as_str()]
    );
    // The field shares the symbol of the method of the same name.
    assert_eq!(
        indexed.symbols_of("m.py", "self.plain = v", "plain"),
        [method.as_str()]
    );
    let kind = |symbol: &str| {
        indexed
            .document("m.py")
            .unwrap()
            .symbols
            .iter()
            .find(|s| s.symbol == symbol)
            .unwrap_or_else(|| panic!("no information for {symbol}"))
            .kind
            .enum_value()
            .unwrap()
    };
    assert_eq!(kind(&class), Kind::Class);
    assert_eq!(kind(&method), Kind::Method);
    assert_eq!(kind(&function), Kind::Function);
    assert!(
        !indexed
            .document("m.py")
            .unwrap()
            .symbols
            .iter()
            .any(|s| s.symbol == global("m/Box#plain."))
    );
}

// ---- rules of the fork: flow, classmethods, annotations, lambdas ----

/// Index a project of the given files, in a new directory. Keep the directory while the test
/// reads the source files.
fn index_files(files: &[(&str, &str)]) -> (tempfile::TempDir, Indexed) {
    let scratch = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(scratch.path().join(name), text).unwrap();
    }
    let indexed = index_at(scratch.path());
    (scratch, indexed)
}

#[test]
fn a_call_of_cls_in_a_classmethod_names_the_parameters_of_init() {
    let lib = "\
class Box:
    def __init__(self, size):
        self.size = size

    @classmethod
    def make(cls, n):
        return cls(size=n)
";
    let text = "\
from lib import Box


class Local(Box):
    @classmethod
    def build(cls, n):
        return cls(size=n)
";
    let (_scratch, indexed) = index_files(&[("lib.py", lib), ("use.py", text)]);
    assert_eq!(
        indexed.symbols_of("lib.py", "cls(size=n)", "size"),
        [global("lib/Box#__init__().(size)")]
    );
    assert_eq!(
        indexed.symbols_of("use.py", "cls(size=n)", "size"),
        [global("lib/Box#__init__().(size)")]
    );
    assert_eq!(indexed.report.references_ambiguous, 0);
}

#[test]
fn an_optional_annotation_gives_the_attributes_of_its_class() {
    let lib = "class Foo:\n    def bar(self):\n        return 1\n";
    let text = "\
from typing import Optional, Union

from lib import Foo


def use(a: Optional[Foo], b: Union[Foo, None], c: Foo | None, d: Optional[\"Foo\"]):
    a.bar()
    b.bar()
    c.bar()
    d.bar()
";
    let (_scratch, indexed) = index_files(&[("lib.py", lib), ("use.py", text)]);
    for context in ["a.bar()", "b.bar()", "c.bar()", "d.bar()"] {
        assert_eq!(
            indexed.symbols_of("use.py", context, "bar"),
            [global("lib/Foo#bar().")],
            "{context}"
        );
    }
    assert_eq!(indexed.report.references_ambiguous, 0);
}

#[test]
fn a_lambda_body_sees_the_parameters_of_the_enclosing_function() {
    let text = "\
def outer(a, b):
    c = 3
    return lambda z: z + a + b + c
";
    let (_scratch, indexed) = index_files(&[("use.py", text)]);
    assert_eq!(
        indexed.symbols_of("use.py", "z + a", "a"),
        [global("use/outer().(a)")]
    );
    assert_eq!(
        indexed.symbols_of("use.py", "+ b", "b"),
        [global("use/outer().(b)")]
    );
    let c = indexed.find("use.py", "c = 3", "c");
    assert_eq!(c.len(), 1);
    assert_eq!(
        indexed.symbols_of("use.py", "+ c", "c"),
        [c[0].symbol.as_str()]
    );
    assert_eq!(indexed.report.references_ambiguous, 0);
}

#[test]
fn a_lambda_parameter_is_a_local_symbol_of_its_own() {
    let text = "\
def outer(z, a):
    f = lambda z: z + a
    g = lambda z: z * 2
    return f, g
";
    let (_scratch, indexed) = index_files(&[("use.py", text)]);
    let outer_z = global("use/outer().(z)");
    // The parameter of `outer` keeps its global symbol.
    assert_eq!(indexed.find("use.py", "outer(z", "z")[0].symbol, outer_z);
    // The parameter of each lambda is a local symbol. Definition and use share it.
    let first = indexed.find("use.py", "lambda z", "z")[0].symbol.clone();
    assert!(first.starts_with("local "), "{first}");
    assert_eq!(indexed.symbols_of("use.py", "z + a", "z"), [first.as_str()]);
    // The two lambdas do not share one symbol. `outer` does not hold either one.
    let second = indexed.find("use.py", "lambda z: z * 2", "z")[0]
        .symbol
        .clone();
    assert!(second.starts_with("local "), "{second}");
    assert_ne!(first, second);
    assert_eq!(
        indexed.symbols_of("use.py", "z * 2", "z"),
        [second.as_str()]
    );
    // The body still sees a parameter of the enclosing function.
    assert_eq!(
        indexed.symbols_of("use.py", "z + a", "a"),
        [global("use/outer().(a)")]
    );
    assert_eq!(indexed.report.references_ambiguous, 0);
}

// ---- builtins as external symbols ----

/// The symbol of a builtin. The version is the typeshed commit of the stub header.
fn builtin(rest: &str) -> String {
    stdlib(&format!("builtins/{rest}"))
}

/// The symbol of a name in the standard library, such as `typing/Any#`.
/// The version is the typeshed commit of the stub header. The builtins and the stubs share it.
fn stdlib(rest: &str) -> String {
    let stub = include_str!("../../../packs/python/data/builtins.py");
    let (_, tail) = stub.split_once("commit ").expect("a commit in the header");
    let hash: String = tail.chars().take_while(char::is_ascii_hexdigit).collect();
    assert_eq!(hash.len(), 40);
    format!(
        "scippy python python-stdlib typeshed-{} {rest}",
        &hash[..12]
    )
}

#[test]
fn builtins_resolve_to_external_symbols() {
    let indexed = index("builtins");
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(at("n = len(items)", "len"), [builtin("len().")]);
    assert_eq!(
        at("isinstance(n, int)", "isinstance"),
        [builtin("isinstance().")]
    );
    assert_eq!(at("isinstance(n, int)", "int"), [builtin("int#")]);
    assert_eq!(at("label = str(n)", "str"), [builtin("str#")]);
    assert_eq!(
        at("class Failure(ValueError)", "ValueError"),
        [builtin("ValueError#")]
    );
    assert_eq!(at("str.join(", "str"), [builtin("str#")]);
    // The references have the reference role.
    for o in indexed.find("use.py", "n = len(items)", "len") {
        assert_eq!(o.symbol_roles, 0);
    }
    assert_eq!(indexed.report.references_external, 7);
    assert_eq!(indexed.report.references_unresolved, 0);

    // The index lists each referenced external symbol once, with kind and display name.
    let externals = &indexed.index.external_symbols;
    let find = |symbol: &str| {
        externals
            .iter()
            .find(|e| e.symbol == symbol)
            .unwrap_or_else(|| panic!("no external symbol {symbol}"))
    };
    use scip::types::symbol_information::Kind;
    let len = find(&builtin("len()."));
    assert_eq!(len.display_name, "len");
    assert_eq!(len.kind.enum_value().unwrap(), Kind::Function);
    assert_eq!(
        find(&builtin("ValueError#")).kind.enum_value().unwrap(),
        Kind::Class
    );
    // A builtin that no reference names is not listed. The list has no duplicates.
    assert!(externals.iter().all(|e| e.symbol != builtin("print().")));
    let mut names: Vec<&str> = externals.iter().map(|e| e.symbol.as_str()).collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count);
    assert_eq!(count, 6);
    // No document holds the symbols of the standard library.
    assert!(
        indexed
            .document("use.py")
            .unwrap()
            .symbols
            .iter()
            .all(|s| !s.symbol.contains("python-stdlib"))
    );
}

#[test]
fn a_local_definition_shadows_the_builtin() {
    let indexed = shared("builtins");
    assert_eq!(
        indexed.symbols_of("own.py", "size = len([])", "len"),
        [global("own/len().")]
    );
    // The builtin `len` is still listed, because use.py references it.
    assert!(
        indexed
            .index
            .external_symbols
            .iter()
            .any(|e| e.symbol == builtin("len()."))
    );
    // A project that only shadows the builtin lists no external symbol of `len`.
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("own.py"),
        "def len(x):\n    return 0\n\n\nsize = len([])\n",
    )
    .unwrap();
    let only = index_at(dir.path());
    assert!(only.index.external_symbols.is_empty());
    assert_eq!(
        only.symbols_of("own.py", "size = len([])", "len"),
        [global("own/len().")]
    );
}

// ---- positions ----

#[test]
fn columns_count_utf8_bytes() {
    let indexed = shared("unicode");
    // `from lib import grüße, 日本`: `grüße` starts at byte 16 and is 7 bytes long.
    let o = indexed.at("use.py", 1, 16);
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].symbol, global("lib/`grüße`()."));
    // `日本` follows `grüße` and `, `, so it starts at byte 25.
    assert_eq!(indexed.symbols_at("use.py", 1, 25), [global("lib/`日本`.")]);
    // `naïve = 日本`: `naïve` is 6 bytes long, so `日本` starts at byte 9.
    assert_eq!(
        indexed.symbols_of("use.py", "naïve = 日本", "日本"),
        [global("lib/`日本`.")]
    );
    assert_eq!(indexed.locate("use.py", "naïve = 日本", "日本").1, 9);
    // The call `grüße("é")` on a line with more non-ASCII text after it.
    assert_eq!(
        indexed.symbols_of("use.py", "x = grüße(", "grüße"),
        [global("lib/`grüße`().")]
    );
}

#[test]
fn crlf_line_endings_keep_the_columns() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.py"), "def f():\r\n    return 1\r\n").unwrap();
    fs::write(
        dir.path().join("b.py"),
        "from a import f\r\n\r\nx = f()\r\n",
    )
    .unwrap();
    let indexed = index_at(dir.path());
    assert_eq!(indexed.symbols_at("b.py", 1, 14), [global("a/f().")]);
    assert_eq!(indexed.symbols_at("b.py", 3, 4), [global("a/f().")]);
    assert_eq!(indexed.symbols_at("a.py", 1, 4), [global("a/f().")]);
}

// ---- syntax errors ----

#[test]
fn a_syntax_error_is_reported_and_the_others_still_index() {
    let indexed = index("syntax_error");
    // The file with the error keeps the facts that the parser found.
    assert!(indexed.document("bad.py").is_some());
    assert!(indexed.document("good.py").is_some());
    assert_eq!(indexed.report.files_skipped, 0);
    assert_eq!(indexed.report.files_indexed, 2);
    let diagnostic = indexed
        .report
        .diagnostics
        .iter()
        .find(|d| d.code == "syntax-error")
        .expect("a syntax-error diagnostic");
    assert_eq!(diagnostic.file.as_deref(), Some("bad.py"));
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(
        indexed.symbols_of("good.py", "value = fine()", "fine"),
        [global("good/fine().")]
    );
}

// ---- Python 3.14 syntax that the grammar rejects (repair_syntax) ----

/// The files of `py314` that got a `repaired-syntax` diagnostic, sorted.
fn repaired_files(indexed: &Indexed) -> Vec<&str> {
    let mut files: Vec<&str> = indexed
        .report
        .diagnostics
        .iter()
        .filter(|d| d.code == "repaired-syntax")
        .filter_map(|d| d.file.as_deref())
        .collect();
    files.sort_unstable();
    files
}

/// Check that each name in `names` is a plain reference to its class in `base.py`.
fn assert_exception_references(indexed: &Indexed, file: &str, context: &str, names: &[&str]) {
    for name in names {
        let found = indexed.find(file, &format!("{context}{name}"), name);
        assert_eq!(found.len(), 1, "{file}: {name}");
        assert_eq!(found[0].symbol, global(&format!("base/{name}#")));
        assert_eq!(
            found[0].symbol_roles, 0,
            "{file}: {name} is a plain reference"
        );
    }
}

#[test]
fn an_except_clause_without_brackets_and_with_three_names_is_repaired() {
    // R-1: the grammar reads `except A, B, C:` as an error.
    let indexed = index("py314");
    assert_eq!(indexed.report.files_skipped, 0);
    assert_eq!(indexed.report.files_indexed, 6);
    assert!(indexed.document("except_many.py").is_some());
    // The first clause names three classes, and the second clause names two.
    assert_exception_references(&indexed, "except_many.py", "except ", &["Boom"]);
    assert_exception_references(&indexed, "except_many.py", "except Boom, ", &["Bust"]);
    assert_exception_references(
        &indexed,
        "except_many.py",
        "except Boom, Bust, ",
        &["Crash"],
    );
    assert_exception_references(&indexed, "except_many.py", "except ", &["Fail"]);
    assert_exception_references(&indexed, "except_many.py", "except Fail, ", &["Bust"]);
    // The source file keeps its commas.
    let text = fs::read_to_string(fixture("py314").join("except_many.py")).unwrap();
    assert!(text.contains("except Boom, Bust, Crash:"));
}

#[test]
fn an_except_star_clause_without_brackets_is_repaired() {
    // R-1: the grammar reads `except* A, B:` as an error, even with two names.
    let indexed = index("py314");
    assert!(indexed.document("except_star.py").is_some());
    assert_exception_references(&indexed, "except_star.py", "except* ", &["Boom"]);
    assert_exception_references(&indexed, "except_star.py", "except* Boom, ", &["Bust"]);
    assert_exception_references(&indexed, "except_star.py", "except* ", &["Crash"]);
}

#[test]
fn a_clause_with_two_names_gives_two_references_and_no_binding() {
    // R-1 gap check: the grammar reads `except A, B:` as the Python 2 form `except A, name:`
    // and gives no error, so the core never calls the repair. The binding rules of the fork
    // have no rule for that form, so `B` is an expression and a reference. This is the right
    // result for Python 3.14. This test pins it. If the fork ever binds `B`, this test fails.
    let indexed = index("py314");
    assert!(indexed.document("except_two.py").is_some());
    assert_exception_references(&indexed, "except_two.py", "except ", &["Boom"]);
    assert_exception_references(&indexed, "except_two.py", "except Boom, ", &["Bust"]);
    // No definition occurrence in the function, and no repair for this file.
    let document = indexed.document("except_two.py").unwrap();
    let definitions: Vec<_> = document
        .occurrences
        .iter()
        .filter(|o| is_definition(o))
        .map(|o| o.symbol.as_str())
        .collect();
    assert_eq!(
        definitions,
        [
            global("except_two/").as_str(),
            global("except_two/run().").as_str()
        ]
    );
    assert!(!repaired_files(&indexed).contains(&"except_two.py"));
}

#[test]
fn a_template_string_is_read_as_an_f_string() {
    // R-2: the grammar 0.23.5 has no t-string.
    let indexed = index("py314");
    assert!(indexed.document("tstring.py").is_some());
    let name = global("tstring/name.");
    let width = global("tstring/width.");
    let at = |context, word| indexed.symbols_of("tstring.py", context, word);
    assert_eq!(at("t\"hello {name", "name"), [name.as_str()]);
    // A raw template, a call, a conversion, a nested field in the format specification, and `=`.
    assert_eq!(at("{render", "render"), [global("base/render().").as_str()]);
    assert_eq!(at("render(name", "name"), [name.as_str()]);
    assert_eq!(at(">{width", "width"), [width.as_str()]);
    assert_eq!(at("{width=", "width"), [width.as_str()]);
    // A template inside an f-string, and an f-string inside a template.
    assert_eq!(at("f\"inner {name", "name"), [name.as_str()]);
    assert_eq!(at("t\"deep {width", "width"), [width.as_str()]);
    // The prefix of the source stays.
    let text = fs::read_to_string(fixture("py314").join("tstring.py")).unwrap();
    assert!(text.contains("plain = t\"hello"));
}

#[test]
fn a_type_parameter_default_is_blanked_and_reported() {
    // R-3: no grammar version knows a default. The repair blanks it. The type parameter, its
    // bound, and every use of it stay. The names inside the default get no occurrence.
    let indexed = index("py314");
    assert!(indexed.document("typeparams.py").is_some());
    let at = |context, word| indexed.find("typeparams.py", context, word);
    let declared = at("class Box[T", "T");
    assert_eq!(declared.len(), 1);
    assert!(is_definition(declared[0]));
    let own = declared[0].symbol.clone();
    assert!(
        own.starts_with("local "),
        "a type parameter is local: {own}"
    );
    assert_eq!(at("item: T", "T")[0].symbol, own);
    assert_eq!(at("-> T:\n        return self", "T")[0].symbol, own);
    // The bound is a reference. The default is not read.
    assert_eq!(at("T: Bust", "Bust")[0].symbol, global("base/Bust#"));
    assert!(at("class Box[T = Boom", "Boom").is_empty());
    assert!(at("Bust = Boom", "Boom").is_empty());
    assert!(at("type Pair[T = Boom", "Boom").is_empty());
    // The alias and the function are declared.
    assert!(is_definition(at("type Pair", "Pair")[0]));
    assert_eq!(
        at("type Pair", "Pair")[0].symbol,
        global("typeparams/Pair.")
    );
    assert!(is_definition(at("def first", "first")[0]));
    // The report says that the pack blanked syntax.
    let diagnostic = indexed
        .report
        .diagnostics
        .iter()
        .find(|d| d.code == "repaired-syntax" && d.file.as_deref() == Some("typeparams.py"))
        .expect("a repaired-syntax diagnostic");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert!(
        diagnostic.message.contains("blanked"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("no occurrence"),
        "{}",
        diagnostic.message
    );
    // The source file keeps its defaults.
    let text = fs::read_to_string(fixture("py314").join("typeparams.py")).unwrap();
    assert!(text.contains("class Box[T = Boom]:"));
}

#[test]
fn a_repair_gives_one_diagnostic_and_a_clean_file_gives_none() {
    // The grammar knows the other new syntax of Python 3.14.
    let indexed = index("py314");
    assert_eq!(repaired_files(&indexed), ["typeparams.py"]);
}

#[test]
fn a_repair_does_not_hide_a_real_syntax_error() {
    // A file that still fails after the repair is reported, and its facts stay.
    let (_scratch, indexed) = index_files(&[
        (
            "a.py",
            "try:\n    pass\nexcept A, B, C:\n    pass\ndef broken(:\n    pass\n",
        ),
        ("good.py", "x = 1\n"),
    ]);
    let lost: Vec<_> = indexed.report.diagnostics.iter().collect();
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert_eq!(lost[0].code, "syntax-error");
    assert_eq!(lost[0].file.as_deref(), Some("a.py"));
    assert!(indexed.document("good.py").is_some());
    assert!(
        !indexed
            .report
            .diagnostics
            .iter()
            .any(|d| d.code == "repaired-syntax")
    );
}

// ---- packages, roots, cycles ----

#[test]
fn packages_resolve_across_roots_and_cycles_end() {
    let indexed = shared("packages");
    // `from pkg import helper` goes through the re-export in pkg/__init__.py.
    assert_eq!(
        indexed.symbols_of("lib/main.py", "x = helper()", "helper"),
        [global("lib/pkg/core/helper().")]
    );
    // The relative import `from ..core import helper`.
    assert_eq!(
        indexed.symbols_of("lib/pkg/sub/leaf.py", "answer = helper()", "helper"),
        [global("lib/pkg/core/helper().")]
    );
    // Two modules in different roots define `helper`. The symbols differ.
    let lib = indexed.find("lib/pkg/core.py", "def helper", "helper");
    let other = indexed.find("other/core.py", "def helper", "helper");
    assert_ne!(lib[0].symbol, other[0].symbol);
    // The import cycle between a.py and b.py resolves and the run ends.
    assert_eq!(
        indexed.symbols_of("lib/pkg/a.py", "return from_b()", "from_b"),
        [global("lib/pkg/b/from_b().")]
    );
    // A call of a method through a class instance resolves to the method.
    assert_eq!(
        indexed.symbols_of("lib/main.py", "box.get()", "get"),
        [global("lib/pkg/core/Box#get().")]
    );
}

// ---- a module and a package of one name ----

#[test]
fn the_manifest_names_the_package_and_its_folder_sets_the_import_root() {
    let indexed = shared("src_layout");
    // `src/demo/ns` has no `__init__.py`. The package folder `src/demo` makes it a namespace
    // package below the import root `src`.
    let symbols = indexed.symbols_of("src/demo/main.py", "f()", "f");
    assert_eq!(symbols, ["scippy python Demo 2.0 src/demo/ns/mod/f()."]);
}

/// Analyze a workspace. Return the hash of its `pyproject.toml` and the symbols of `mod.py`.
fn manifest_view(workspace: &PreparedWorkspace) -> (Option<String>, Vec<String>) {
    let result = analyze(workspace).unwrap();
    let snapshot = result.snapshot();
    let hash = snapshot
        .run
        .inputs
        .iter()
        .find(|input| input.path == "pyproject.toml")
        .and_then(|input| input.sha256.clone());
    let symbols = snapshot
        .entities
        .iter()
        .filter(|e| snapshot.files[e.file.0 as usize].path == *"mod.py")
        .map(|e| e.symbol.clone())
        .collect();
    (hash, symbols)
}

/// The hash of the manifest in a project that holds only that manifest.
fn manifest_hash(root: &Path, text: &str) -> Option<String> {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("pyproject.toml"), text).unwrap();
    let request = IndexRequest::new(root, "");
    let workspace = PreparedWorkspace::new(&request, &[&PythonScippyPack]).unwrap();
    manifest_view(&workspace).0
}

#[test]
fn the_hashed_manifest_is_the_parsed_manifest() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("project");
    fs::create_dir(&dir).unwrap();
    let manifest = |name: &str| format!("[project]\nname = \"{name}\"\nversion = \"1.0\"\n");
    fs::write(dir.join("pyproject.toml"), manifest("Before")).unwrap();
    fs::write(dir.join("mod.py"), "def f():\n    return 1\n").unwrap();
    let request = IndexRequest::new(&dir, "");
    let workspace = PreparedWorkspace::new(&request, &[&PythonScippyPack]).unwrap();
    // The manifest changes after the run hashed it and before the packs parse it.
    fs::write(dir.join("pyproject.toml"), manifest("After")).unwrap();
    let (hash, symbols) = manifest_view(&workspace);
    // The symbols name the package that the hashed bytes name.
    assert!(!symbols.is_empty());
    assert!(
        symbols.iter().all(|s| s.contains(" Before 1.0 ")),
        "{symbols:?}"
    );
    // The hash is the hash of the old bytes, not of the bytes on disk now.
    let before = manifest_hash(&scratch.path().join("before"), &manifest("Before"));
    let after = manifest_hash(&scratch.path().join("after"), &manifest("After"));
    assert!(hash.is_some() && after.is_some());
    assert_eq!(hash, before);
    assert_ne!(hash, after);
}

#[test]
fn a_package_shadows_a_module_of_the_same_name() {
    let indexed = index("collision");
    // `a/__init__.py` wins, as in the Python import system. `a.py` is shadowed. The run succeeds.
    assert!(indexed.document("a.py").is_none());
    assert!(indexed.document("a/__init__.py").is_some());
    assert_eq!(indexed.report.files_skipped, 0);
    assert_eq!(indexed.report.files_shadowed, 1);
    assert_eq!(indexed.report.files_indexed, 2);
    let warning = indexed
        .report
        .diagnostics
        .iter()
        .find(|d| d.code == "shadowed-file")
        .expect("a shadowed-file diagnostic");
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.file.as_deref(), Some("a.py"));
    assert!(warning.message.contains("a/__init__.py"), "{warning}");
    // The import reaches the package.
    assert_eq!(
        indexed.symbols_of("use.py", "from a import f", "f"),
        [global("a/f().")]
    );
    assert_eq!(
        indexed.symbols_of("use.py", "value = f()", "f"),
        [global("a/f().")]
    );
    // No symbol of the shadowed module exists.
    assert!(!indexed.has_symbol("use.py", &global("a/only_in_module().")));
}

#[test]
fn a_shadowed_module_below_an_import_root_gets_the_same_policy() {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("src/util.py", "def helper():\n    return 1\n"),
        ("src/util/__init__.py", "def helper():\n    return 2\n"),
        ("src/util/extra.py", "def more():\n    return 3\n"),
        (
            "src/main.py",
            "from util import helper\nfrom util.extra import more\n",
        ),
        // No package of this name. The module stays.
        ("src/solo.py", "def one():\n    return 4\n"),
    ] {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }
    let indexed = index_at(dir.path());
    assert!(indexed.document("src/util.py").is_none());
    assert!(indexed.document("src/solo.py").is_some());
    assert_eq!(indexed.report.files_skipped, 0);
    assert_eq!(indexed.report.files_shadowed, 1);
    assert_eq!(
        indexed.symbols_of("src/main.py", "import helper", "helper"),
        [global("src/util/helper().")]
    );
    assert_eq!(
        indexed.symbols_of("src/main.py", "import more", "more"),
        [global("src/util/extra/more().")]
    );
}

// ---- input limits ----

#[test]
fn the_file_limit_skips_a_large_file_with_a_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("small.py"), "x = 1\n").unwrap();
    fs::write(
        dir.path().join("big.py"),
        format!("x = 1\n{}", "#".repeat(100)),
    )
    .unwrap();
    let mut request = IndexRequest::new(dir.path(), "");
    request.limits = InputLimits {
        max_file_bytes: 50,
        max_total_bytes: 1000,
    };
    let indexed = index_with(request);
    assert!(indexed.document("small.py").is_some());
    assert!(indexed.document("big.py").is_none());
    assert!(
        indexed
            .report
            .diagnostics
            .iter()
            .any(|d| d.code == "file-too-large" && d.file.as_deref() == Some("big.py"))
    );
}

#[test]
fn the_total_limit_stops_the_run_with_an_error_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.py", "b.py", "c.py"] {
        fs::write(dir.path().join(name), "x = 1\n").unwrap();
    }
    let mut request = IndexRequest::new(dir.path(), "");
    let limits = InputLimits {
        max_file_bytes: 100,
        max_total_bytes: 14,
    };
    request.limits = limits;
    let indexed = index_with(request);
    assert_eq!(indexed.report.files_indexed, 2);
    let error = indexed
        .report
        .diagnostics
        .iter()
        .find(|d| d.code == "input-limit-reached")
        .expect("a limit diagnostic");
    assert_eq!(error.severity, Severity::Error);
    assert_eq!(error.file.as_deref(), Some("c.py"));

    // The error is lost input: a strict publication refuses the result.
    let mut lossy = IndexRequest::new(dir.path(), dir.path().join("lossy.scip"));
    lossy.limits = limits;
    let result = PreparedWorkspace::new(&lossy, &[&PythonScippyPack])
        .and_then(|workspace| analyze(&workspace))
        .unwrap();
    assert!(!result.snapshot().input_complete());
}

// ---- determinism ----

#[test]
fn another_checkout_root_changes_only_the_root_uri() {
    let copy = tempfile::tempdir().unwrap();
    copy_tree(&fixture("packages"), copy.path());
    let normalised = |mut indexed: Cached| {
        let metadata = indexed.index.metadata.as_mut().unwrap();
        metadata.project_root.clear();
        metadata.tool_info.as_mut().unwrap().version.clear();
        indexed.index.write_to_bytes().unwrap()
    };
    let here = shared("packages");
    let there = index_at(copy.path());
    assert_ne!(
        here.index.metadata.project_root,
        there.index.metadata.project_root
    );
    assert_eq!(normalised(here), normalised(there.view));
}

// ---- the official scip CLI ----

const SCIP_FIXTURES: &[&str] = &[
    "alias",
    "stubs",
    "params",
    "assign",
    "builtins",
    "flow",
    "fields",
    "unicode",
    "packages",
    "members",
    "modules",
    "overrides",
    "overrides_later",
    "ambiguous",
    "shadow",
    "unresolved",
    "syntax_error",
];

#[test]
fn the_lint_tolerance_accepts_only_a_defined_relationship_target() {
    let indexed = shared("overrides_later");
    let target = global("z_base/Base#run().");
    let line = |target: &str| {
        format!(
            "error: symbol 'x' (#1) (in symbols for file a_child.py) has a relationship to '{target}' (#2), \
             but couldn't find #2 in external symbols or some other document"
        )
    };
    assert!(lint_problems(&line(&target), &indexed.index).is_empty());
    // A target that the index does not define stays a problem.
    assert_eq!(lint_problems(&line("nowhere"), &indexed.index).len(), 1);
    // Any other message stays a problem.
    assert_eq!(
        lint_problems("error: found empty symbol in index", &indexed.index).len(),
        1
    );
    // The CLI log timestamp is allowed. Other text before the message is not.
    let stamped = format!("2026/11/09 10:06:05 {}", line(&target));
    assert!(lint_problems(&stamped, &indexed.index).is_empty());
    let other = format!("warning: {}", line(&target));
    assert_eq!(lint_problems(&other, &indexed.index).len(), 1);
}

#[test]
fn every_relationship_target_has_symbol_information() {
    for name in SCIP_FIXTURES {
        let indexed = shared(name);
        let defined = defined_symbols(&indexed.index);
        for document in &indexed.index.documents {
            for info in &document.symbols {
                for relationship in &info.relationships {
                    assert!(
                        defined.contains(relationship.symbol.as_str()),
                        "{name}: {} has a relationship to {}, which no document defines",
                        info.symbol,
                        relationship.symbol
                    );
                }
            }
        }
    }
}

#[test]
fn scip_lint_accepts_every_fixture_index() {
    let Some(scip) = scip() else { return };
    for name in SCIP_FIXTURES {
        let indexed = shared(name);
        let output = run(
            &scip,
            &fixture(name),
            &["lint", indexed.path.to_str().unwrap()],
        );
        let text = String::from_utf8_lossy(&output.stdout).to_string()
            + &String::from_utf8_lossy(&output.stderr);
        let problems = lint_problems(&text, &indexed.index);
        assert!(problems.is_empty(), "{name}: {problems:?}");
    }
}

#[test]
fn scip_test_accepts_the_annotated_sources() {
    let Some(scip) = scip() else { return };
    for name in SCIP_FIXTURES {
        let indexed = shared(name);
        let mut args = vec![
            "test",
            "--from",
            indexed.path.to_str().unwrap(),
            "--comment-syntax",
            "#",
        ];
        // The syntax-error fixture has a file that is not in the index on purpose.
        if *name != "syntax_error" {
            args.push("--check-documents");
        }
        // `scip test` reads the directory from its first argument.
        args.push(".");
        let output = run(&scip, &fixture(name), &args);
        assert!(output.status.success(), "{name}");
    }
}

#[test]
fn scip_snapshot_matches_the_golden_files() {
    let Some(scip) = scip() else { return };
    let scratch = tempfile::tempdir().unwrap();
    for (name, files) in [
        ("alias", &["src/services.py", "src/app.py"][..]),
        ("ambiguous", &["c.py"][..]),
        ("shadow", &["outer.py", "other.py"][..]),
        ("unicode", &["lib.py", "use.py"][..]),
    ] {
        let indexed = shared(name);
        let out = scratch.path().join(name);
        let output = run(
            &scip,
            &fixture(name),
            &[
                "snapshot",
                "--from",
                indexed.path.to_str().unwrap(),
                "--to",
                out.to_str().unwrap(),
                "--comment-syntax",
                "#",
                // The default `--strict=true` fails on every index in scip 0.10.0.
                "--strict=false",
            ],
        );
        assert!(output.status.success(), "{name}");
        for file in files {
            let actual = fs::read_to_string(out.join(file)).unwrap();
            check_golden(&format!("{name}/{file}"), &actual);
        }
    }
}

// ---- an annotated factory chain ----

/// The number of uses in `annotated_chain/tests/probe.py`.
const CHAIN_USES: usize = 20;

#[test]
fn each_member_of_an_annotated_factory_chain_resolves() {
    // A chain of six factories with `-> T`: the annotation gives the type at each step.
    let indexed = index("annotated_chain");
    assert_eq!(indexed.report.files_skipped, 0);
    assert_eq!(indexed.report.references_unresolved, 0);

    let probe = "tests/probe.py";
    for use_ in 0..CHAIN_USES {
        let context = format!("def use{use_}(d):\n    return wrap().resolve(d).node");
        for (word, target) in [
            ("wrap", "tests/probe/wrap()."),
            ("resolve", "src/pkg/_core/Address#resolve()."),
            ("node", "src/pkg/_core/Resolution#node."),
        ] {
            let found = indexed.find(probe, &context, word);
            assert_eq!(found.len(), 1, "use{use_}: {word}");
            assert_eq!(found[0].symbol, global(target), "use{use_}: {word}");
        }
    }
}

// ---- unions: one occurrence for each candidate of unrelated classes ----

#[test]
fn a_base_class_in_a_class_body_gives_its_own_member() {
    // `Request.attributes` in the body of `JsonRequest` names the member of `Request`. It is no
    // `self.attributes`, so the annotated member of the subclass must not win. The own object
    // of a method (`self`) still gets the annotated member of the most derived class.
    let indexed = index("base_attribute");
    assert_eq!(
        indexed.symbols_of("requests.py", "= Request.attributes + (", "attributes"),
        [global("requests/Request#attributes.")]
    );
    assert_eq!(
        indexed.symbols_of("requests.py", "return self.attributes", "attributes"),
        [global("requests/JsonRequest#attributes.")]
    );
    // A value of the base class type in a method is not the own object either.
    assert_eq!(
        indexed.symbols_of("requests.py", "return request.attributes", "attributes"),
        [global("requests/Request#attributes.")]
    );
}

/// The receiver rule of the Python pack. Each test compares the final references of the fixture.
///
/// Before step F, the core took the first parameter of every method as the receiver. It ignored
/// `@staticmethod`. The old output (D1): `value.x` in `Child.read` resolved to `Child#x`, the
/// member of the enclosing class. The new output: `Base#x`, the member that the annotation
/// names.
#[test]
fn a_static_method_has_no_receiver_so_its_annotation_decides() {
    let indexed = index("receivers");
    assert_eq!(
        indexed.symbols_of("a.py", "return value.x", "x"),
        [global("a/Base#x.")],
        "the old output was a/Child#x."
    );
    // The first parameter of a static method has any name. It is an ordinary parameter.
    assert_eq!(
        indexed.symbols_of("a.py", "return stat.x", "x"),
        [global("a/Base#x.")]
    );
}

#[test]
fn an_instance_method_a_class_method_and_a_property_keep_their_receiver() {
    let indexed = index("receivers");
    for context in ["return inst.x", "return kls.x", "return prp.x"] {
        assert_eq!(
            indexed.symbols_of("a.py", context, "x"),
            [global("a/Child#x.")],
            "{context}"
        );
    }
}

#[test]
fn super_in_a_method_selects_the_member_through_the_order_of_the_class() {
    let indexed = index("receivers");
    // `Both(Right, Left)`: `Right` comes first.
    assert_eq!(
        indexed.symbols_of("a.py", "return super().x\n\n    @staticmethod", "x"),
        [global("a/Right#x.")]
    );
    assert_eq!(
        indexed.symbols_of("a.py", "return self.x", "x"),
        [global("a/Right#x.")]
    );
}

#[test]
fn a_nested_function_that_binds_the_receiver_name_hides_the_receiver() {
    let indexed = index("receivers");
    // `inner(o1: Base)` binds `o1` again. The annotation decides.
    assert_eq!(
        indexed.symbols_of("a.py", "return o1.x", "x"),
        [global("a/Base#x.")]
    );
    // `inner()` binds nothing. `o2` is still the receiver.
    assert_eq!(
        indexed.symbols_of("a.py", "return o2.x", "x"),
        [global("a/Child#x.")]
    );
}

/// The classes that got a `hierarchy-inconsistent` diagnostic, as (file, byte range).
fn inconsistent_classes(indexed: &Indexed) -> Vec<(String, (u32, u32))> {
    indexed
        .report
        .diagnostics
        .iter()
        .filter(|d| d.code == "hierarchy-inconsistent")
        .map(|d| (d.file.clone().expect("a file"), d.range.expect("a range")))
        .collect()
}

#[test]
fn an_inconsistent_hierarchy_gives_a_diagnostic_and_chooses_no_order() {
    let indexed = index("inconsistent_hierarchy");
    // Only `Z(X, Y)` has no C3 order. The diagnostic names its file and its name.
    let (line, column) = indexed.locate("classes.py", "class Z(X, Y):", "Z");
    let source = fs::read_to_string(indexed.root.join("classes.py")).unwrap();
    let start: usize = source
        .split_inclusive('\n')
        .take(line as usize - 1)
        .map(str::len)
        .sum::<usize>()
        + column as usize;
    assert_eq!(
        inconsistent_classes(&indexed),
        [("classes.py".to_string(), (start as u32, start as u32 + 1))]
    );
    // `self.m()` in `Z` needs the order, so no order picks one method. The reference keeps both
    // candidates as competing, not as a union, so it has no occurrence. The old output chose
    // `X.m`, the first class of the depth-first order. In `Fine(Y)`, the order is consistent.
    assert!(
        indexed
            .symbols_of(
                "classes.py",
                "class Z(X, Y):\n    def run(self):\n        return self.m()",
                "m"
            )
            .is_empty()
    );
    assert_eq!(
        indexed.symbols_of(
            "classes.py",
            "class Fine(Y):\n    def run(self):\n        return self.m()",
            "m"
        ),
        [global("classes/Y#m().")]
    );
}

/// The analysis of a fixture.
fn analysis_of(name: &str) -> scippy_core::AnalysisResult {
    let request = IndexRequest::new(fixture(name), "");
    PreparedWorkspace::new(&request, &[&PythonScippyPack])
        .and_then(|workspace| analyze(&workspace))
        .unwrap()
}

#[test]
fn a_cycle_of_supertypes_ends_and_gives_the_diagnostic() {
    let (_scratch, indexed) = index_files(&[
        ("a.py", "from b import B\n\n\nclass A(B):\n    pass\n"),
        ("b.py", "from a import A\n\n\nclass B(A):\n    pass\n"),
        ("c.py", "from b import B\n\n\nclass C(B):\n    pass\n"),
    ]);
    // `A` and `B` form the cycle. `C` has a failed supertype, so it has no order either.
    assert_eq!(inconsistent_classes(&indexed).len(), 3);
}

#[test]
fn generic_leaves_the_base_list_when_a_later_base_has_arguments() {
    // CPython drops `Generic[T]` from the bases when a later base has type arguments. The order
    // of `Q` is Q, Base, Generic, object.
    let (_scratch, indexed) = index_files(&[(
        "m.py",
        "from typing import Generic, TypeVar\n\
         T = TypeVar(\"T\")\n\n\n\
         class Base(Generic[T]):\n    def m(self):\n        pass\n\n\n\
         class Q(Generic[T], Base[T]):\n    def n(self):\n        return self.m()\n\n\n\
         class S(Q[int]):\n    def k(self):\n        return self.m()\n",
    )]);
    // Before the fix, `Q` and its subclass `S` both got the diagnostic.
    assert_eq!(inconsistent_classes(&indexed), []);
}

#[test]
fn a_base_that_adds_no_members_does_not_break_the_order() {
    // `Generic[T]` adds no members, so its place never matters. Two plain classes in the wrong
    // order have no order.
    let (_scratch, indexed) = index_files(&[(
        "m.py",
        "from typing import Generic, TypeVar\n\
         T = TypeVar(\"T\")\n\n\n\
         class Base(Generic[T]):\n    pass\n\n\n\
         class Fine(Generic[T], Base):\n    pass\n\n\n\
         class A:\n    pass\n\n\n\
         class B(A):\n    pass\n\n\n\
         class C(A, B):\n    pass\n",
    )]);
    let classes = inconsistent_classes(&indexed);
    assert_eq!(classes.len(), 1, "{classes:?}");
}

#[test]
fn a_later_declaration_gives_the_bases_when_the_first_has_none() {
    // The first declaration has no base, so the second one gives the order of `A`.
    let (_scratch, indexed) = index_files(&[(
        "m.py",
        "class B:\n    def f(self):\n        pass\n\n\n\
         class A:\n    pass\n\n\n\
         class A(B):\n    def g(self):\n        return self.f()\n",
    )]);
    assert_eq!(inconsistent_classes(&indexed), []);
    assert_eq!(
        indexed.symbols_of("m.py", "return self.f()", "f"),
        [global("m/B#f().")]
    );
}

#[test]
fn a_real_failure_in_one_declaration_still_warns() {
    // One declaration of `Compat` has no C3 order, and only it warns. `Sub` can derive from the other.
    let (_scratch, indexed) = index_files(&[(
        "m.py",
        "import sys\n\n\n\
         class A:\n    pass\n\n\n\
         class B(A):\n    pass\n\n\n\
         if sys.argv:\n    class Compat(A, B):\n        pass\nelse:\n    class Compat(B):\n        pass\n\n\n\
         class Sub(Compat):\n    pass\n",
    )]);
    assert_eq!(inconsistent_classes(&indexed).len(), 1);
}

#[test]
fn the_occurrences_of_a_union_are_the_same_in_every_run() {
    let first = index("unions");
    let second = index("unions");
    let bytes = |indexed: &Indexed| std::fs::read(&indexed.path).unwrap();
    assert_eq!(bytes(&first), bytes(&second));
    // The candidates stand in the order of their symbols.
    let symbols = first.symbols_of("shapes.py", "return f.size()", "size");
    let mut sorted = symbols.clone();
    sorted.sort_unstable();
    assert_eq!(symbols, sorted);
}

#[test]
fn a_union_of_unrelated_classes_gets_one_occurrence_for_each_member() {
    let indexed = index("unions");
    // `e: ListExpr | TupleExpr` then `e.items`: two classes with no relation.
    let items = [
        global("shapes/ListExpr#items."),
        global("shapes/TupleExpr#items."),
    ];
    assert_eq!(
        indexed.symbols_of("shapes.py", "return e.items", "items"),
        items
    );
    // A guard with a tuple of classes gives the same union.
    assert_eq!(
        indexed.symbols_of("shapes.py", "return x.items", "items"),
        items
    );
    // A method is a member too.
    assert_eq!(
        indexed.symbols_of("shapes.py", "return u.render()", "render"),
        [
            global("shapes/ListExpr#render()."),
            global("shapes/TupleExpr#render().")
        ]
    );
    // The occurrences share one range and one role, and none is a definition.
    let occurrences = indexed.find("shapes.py", "return e.items", "items");
    assert_eq!(occurrences.len(), 2);
    assert_eq!(occurrences[0].range, occurrences[1].range);
    assert_eq!(occurrences[0].symbol_roles, occurrences[1].symbol_roles);
    assert!(occurrences.iter().all(|o| !is_definition(o)));
    // The report counts them as ambiguous references that became unions.
    assert_eq!(indexed.report.references_union, 8);
    assert_eq!(indexed.report.references_ambiguous, 8);
}

#[test]
fn related_owners_are_an_override_chain_with_one_occurrence_for_each_override() {
    let indexed = index("unions");
    // `Child` inherits `Base`: an override chain. The receiver can be either class, so the
    // index names the base declaration and the override.
    let base_and_child = [
        global("shapes/Base#render()."),
        global("shapes/Child#render()."),
    ];
    assert_eq!(
        indexed.symbols_of("shapes.py", "return r.render()", "render"),
        base_and_child
    );
    assert_eq!(
        indexed.symbols_of("shapes.py", "return g.render()", "render"),
        base_and_child
    );
    // An unrelated class joins the chain: the value can be of any of the three classes.
    assert_eq!(
        indexed.symbols_of("shapes.py", "return m.render()", "render"),
        [
            global("shapes/Base#render()."),
            global("shapes/Child#render()."),
            global("shapes/Solo#render().")
        ]
    );
}

#[test]
fn a_union_of_any_size_names_every_member() {
    let indexed = index("unions");
    assert_eq!(
        indexed.symbols_of("shapes.py", "return v.size()", "size"),
        [
            global("shapes/Five#size()."),
            global("shapes/Four#size()."),
            global("shapes/One#size()."),
            global("shapes/Three#size()."),
            global("shapes/Two#size().")
        ]
    );
}

#[test]
fn related_classes_that_each_set_an_attribute_are_a_union() {
    let text = "\
class Base:
    size: int = 0


class Child(Base):
    size: int = 1


def use(a: Base | Child):
    return a.size
";
    let (_scratch, indexed) = index_files(&[("m.py", text)]);
    assert_eq!(
        indexed.symbols_of("m.py", "return a.size", "size"),
        [global("m/Base#size."), global("m/Child#size.")]
    );
}

#[test]
fn an_if_with_else_hides_the_binding_before_it() {
    let lib = "def f():\n    return 0\n\n\ndef g():\n    return 0\n";
    let text = "\
from lib import f, g

if cond:
    def f():
        return 1
else:
    def f():
        return 2

value = f()

if cond:
    def g():
        return 1

other = g()
";
    let (_scratch, indexed) = index_files(&[("lib.py", lib), ("use.py", text)]);
    // Both branches define `f`, so the import of `f` is not reachable after the statement.
    assert_eq!(
        indexed.symbols_of("use.py", "value = f()", "f"),
        [global("use/f().")]
    );
    // An `elif` chain with an `else`, and a branch that nests a loop with an `if`.
    // Every path through the statement binds the name.
    let more = "\
from lib import f, g

if cond:
    def f():
        return 1
elif other:
    def f():
        return 2
else:
    def f():
        return 3

chain = f()

if cond:
    def g():
        return 1
else:
    for item in items:
        if item:
            def g():
                return 2
    def g():
        return 3

nested = g()
";
    let (_more_scratch, more_indexed) = index_files(&[("lib.py", lib), ("use.py", more)]);
    assert_eq!(
        more_indexed.symbols_of("use.py", "chain = f()", "f"),
        [global("use/f().")]
    );
    assert_eq!(
        more_indexed.symbols_of("use.py", "nested = g()", "g"),
        [global("use/g().")]
    );
    // One branch only: the import stays reachable. The reference has two targets and none is
    // chosen.
    assert!(indexed.find("use.py", "other = g()", "g").is_empty());
    assert_eq!(indexed.report.references_ambiguous, 1);
}

#[test]
fn a_nested_function_and_a_trailing_comment_do_not_drop_a_path_at_a_join() {
    let lib = "def f():\n    return 0\n";
    let text = "\
from lib import f


def outer():
    def inner():
        return 1
    # a comment after the nested function


if cond:
    def f():
        return 1
    # a comment in the branch
else:
    def f():
        return 2
# a comment after the join

value = f()


def run(cond):
    if cond:
        def helper():
            return 1
        # a comment after the nested function
    else:
        def helper():
            return 2
    # a comment after the join
    return helper()
";
    let (_scratch, indexed) = index_files(&[("lib.py", lib), ("use.py", text)]);
    assert_eq!(
        indexed.symbols_of("use.py", "value = f()", "f"),
        [global("use/f().")]
    );
    let helper = indexed.symbols_of("use.py", "return helper()", "helper");
    assert_eq!(helper.len(), 1, "{helper:?}");
    assert!(helper[0].starts_with("local "), "{helper:?}");
    assert_eq!(indexed.report.references_ambiguous, 0);
}

/// Each case starts with `from lib import f`. A later `use(f)` names one target when every path
/// through the code before it binds `f` anew, and none when the import is still one choice.
#[test]
fn a_binding_is_replaced_only_when_every_path_binds_the_name_anew() {
    let cases: &[(&str, bool, &str)] = &[
        (
            "both_import",
            true,
            "if c:\n    from one import f\nelse:\n    from one import f\nuse(f)",
        ),
        (
            "nested",
            true,
            "if c:\n    if d:\n        f = 1\n    else:\n        f = 2\nelse:\n    f = 3\nuse(f)",
        ),
        (
            "inner_block",
            true,
            "for x in c:\n    if x:\n        f = 1\n    else:\n        f = 2\n    use(f)",
        ),
        (
            "in_function",
            true,
            "def run():\n    from lib import f\n    if c:\n        f = 1\n    else:\n        f = 2\n    use(f)",
        ),
        (
            "later_function",
            true,
            "if c:\n    f = 1\nelse:\n    f = 2\ndef run():\n    use(f)",
        ),
        (
            "with_body",
            true,
            "if c:\n    with c as f:\n        pass\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "earlier_function",
            false,
            "def run():\n    use(f)\nif c:\n    f = 1\nelse:\n    f = 2",
        ),
        (
            "outer_block",
            false,
            "if d:\n    if c:\n        f = 1\n    else:\n        f = 2\nuse(f)",
        ),
        (
            "after_loop",
            false,
            "for x in c:\n    if x:\n        f = 1\n    else:\n        f = 2\nuse(f)",
        ),
        (
            "no_else",
            false,
            "if c:\n    f = 1\nelif d:\n    f = 2\nuse(f)",
        ),
        (
            "elif_misses",
            false,
            "if c:\n    f = 1\nelif d:\n    pass\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "loop_in_branch",
            false,
            "if c:\n    for x in d:\n        f = 1\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "loop_target",
            false,
            "if c:\n    for f in d:\n        pass\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "try_in_branch",
            false,
            "if c:\n    try:\n        f = 1\n    except E:\n        pass\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "match_in_branch",
            false,
            "if c:\n    match d:\n        case 1:\n            f = 1\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "annotation",
            false,
            "if c:\n    f: int\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "short_circuit",
            false,
            "if c:\n    d and (f := 1)\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "class_in_branch",
            false,
            "if c:\n    class K:\n        f = 1\nelse:\n    f = 2\nuse(f)",
        ),
        (
            "loop_else",
            false,
            "for x in c:\n    f = 1\nelse:\n    f = 2\nuse(f)",
        ),
    ];
    let mut files: Vec<(String, String)> = ["lib", "one"]
        .iter()
        .map(|name| (format!("{name}.py"), "def f():\n    pass\n".to_owned()))
        .collect();
    for (name, _, code) in cases {
        files.push((
            format!("{name}.py"),
            format!("from lib import f\n\n{code}\n"),
        ));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    let (_scratch, indexed) = index_files(&files);
    for (name, replaced, _) in cases {
        let found = indexed.symbols_of(&format!("{name}.py"), "use(f)", "f");
        // Two targets give no occurrence: none is chosen.
        let one = found.len() == 1 && found[0] != global("lib/f().");
        assert_eq!(one, *replaced, "{name}: {found:?}");
        assert!(one || found.is_empty(), "{name}: {found:?}");
    }
}

/// A written type holds for later assignments, so the statement does not replace its binding.
#[test]
fn an_annotation_before_an_if_with_else_keeps_its_type() {
    let text = "\
class Base:
    def go(self):
        pass


class One(Base):
    def go(self):
        pass


class Two(Base):
    pass


def run(c, arg: Base):
    value: Base
    if c:
        value = One()
        arg = One()
    else:
        value = Two()
        arg = Two()
    value.go()
    arg.go()
";
    let (_scratch, indexed) = index_files(&[("use.py", text)]);
    for context in ["value.go()", "arg.go()"] {
        assert_eq!(
            indexed.symbols_of("use.py", context, "go"),
            [global("use/Base#go().")],
            "{context}"
        );
    }
}

/// What a module and a class give to other code is what the last block of it left.
#[test]
fn a_replaced_binding_is_no_member_of_its_module_or_class() {
    let lib = "def f():\n    pass\n";
    let both = "from lib import f\n\nif c:\n    def f():\n        pass\nelse:\n    def f():\n        pass\n";
    let classes = "\
from lib import f


class K:
    f = f
    if c:
        def f(self):
            pass
    else:
        def f(self):
            pass


K().f()
";
    let text = "from both import f\n\nf()\n";
    let (_scratch, indexed) = index_files(&[
        ("lib.py", lib),
        ("both.py", both),
        ("classes.py", classes),
        ("use.py", text),
    ]);
    assert_eq!(
        indexed.symbols_of("use.py", "f()", "f"),
        [global("both/f().")]
    );
    assert_eq!(
        indexed.symbols_of("classes.py", "K().f()", "f"),
        [global("classes/K#f().")]
    );
}

#[test]
fn an_assignment_expression_binds_in_the_enclosing_function() {
    let indexed = shared("syntax");
    let at = |context, word| indexed.find("walrus.py", context, word);
    let defined = at("(found :=", "found");
    assert_eq!(defined.len(), 1);
    assert!(is_definition(defined[0]));
    assert_eq!(at("return found", "found")[0].symbol, defined[0].symbol);
    // A comprehension binds the name in the function around it.
    let kept = at("(y :=", "y");
    assert!(is_definition(kept[0]));
    assert_eq!(at("return kept, y", "y")[0].symbol, kept[0].symbol);
    assert_eq!(at("x + total", "total")[0].symbol, global("walrus/total."));
}

/// `:=` in a comprehension binds in the function or the module around it, through several
/// comprehensions, and before the element that reads it. A lambda keeps its own names.
#[test]
fn an_assignment_expression_leaves_every_comprehension_and_no_lambda() {
    let text = "\
items = []
kept = [first for x in items if (first := x)]
use(first)
nested = [[second for y in x if (second := y)] for x in items]
use(second)
lazy = (lambda: (third := 1))
use(third)


def run():
    global fourth
    [fourth for x in items if (fourth := x)]


use(fourth)
fourth = 0
";
    let (_scratch, indexed) = index_files(&[("use.py", text)]);
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(at("use(first)", "first"), [global("use/first.")]);
    assert_eq!(at("[first for", "first"), [global("use/first.")]);
    assert_eq!(at("use(second)", "second"), [global("use/second.")]);
    assert_eq!(at("[second for", "second"), [global("use/second.")]);
    assert!(at("use(third)", "third").is_empty());
    assert_eq!(at("[fourth for", "fourth"), [global("use/fourth.")]);
}

#[test]
fn a_project_module_named_typing_wins_over_the_stub() {
    let scratch = tempfile::tempdir().unwrap();
    fs::write(scratch.path().join("typing.py"), "class Any:\n    pass\n").unwrap();
    fs::write(
        scratch.path().join("use.py"),
        "from typing import Any\n\nvalue: Any\n",
    )
    .unwrap();
    let indexed = index_at(scratch.path());
    assert_eq!(
        indexed.symbols_of("use.py", "value: Any", "Any"),
        [global("typing/Any#")]
    );
    assert!(indexed.index.external_symbols.is_empty());
}

/// The module of the library keeps its name against a folder with no package file, and against a
/// module under a root that does not lie above the importing file.
#[test]
fn a_folder_or_a_distant_module_does_not_win_over_the_standard_library() {
    let scratch = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("logging/notes.py", ""),
        ("tool/pyproject.toml", "[project]\nname = \"tool\"\n"),
        ("tool/json.py", "def dumps():\n    pass\n"),
        ("tool/inside.py", "import json\n\njson.dumps()\n"),
        (
            "use.py",
            "import json\nimport logging\n\njson.dumps()\nlogging.info()\n",
        ),
    ] {
        let file = scratch.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let indexed = index_at(scratch.path());
    assert_eq!(
        indexed.symbols_of("tool/inside.py", "json.dumps()", "dumps"),
        [global("tool/json/dumps().")]
    );
    for word in ["dumps", "info"] {
        let found = indexed.symbols_of("use.py", &format!(".{word}()"), word);
        assert!(found.iter().all(|s| !s.starts_with(PREFIX)), "{found:?}");
    }
}

#[test]
fn the_branches_of_an_if_and_an_else_do_not_merge_their_bases() {
    // Only one `class Compat` runs. `MixinImpl` derives `Mixin`, so the bases of both branches
    // together (`Mixin`, `MixinImpl`) have no C3 order. Each branch alone has one.
    let (_scratch, indexed) = index_files(&[(
        "m.py",
        "import sys\n\n\n\
         class Mixin:\n    def m(self):\n        pass\n\n\n\
         class MixinImpl(Mixin):\n    def m(self):\n        pass\n\n\n\
         if sys.argv:\n    class Compat(Mixin):\n        pass\nelse:\n    class Compat(MixinImpl):\n        pass\n\n\n\
         class Sub(Compat):\n    def k(self):\n        return self.m()\n",
    )]);
    // Before the fix, `Compat` and `Sub` got a false `hierarchy-inconsistent` warning.
    assert_eq!(inconsistent_classes(&indexed), []);
    // `Sub` derives from one of the two, so each branch gives a member.
    assert_eq!(
        indexed.symbols_of("m.py", "return self.m()", "m"),
        [global("m/Mixin#m()."), global("m/MixinImpl#m().")]
    );
}

#[test]
fn a_class_that_names_its_earlier_declaration_as_a_base_has_no_cycle() {
    // `class A(A)` extends the earlier class `A`. Both have one symbol, so it is no cycle.
    let (_scratch, indexed) = index_files(&[(
        "m.py",
        "class A:\n    def f(self):\n        pass\n\n\n\
         class A(A):\n    def g(self):\n        return self.f()\n\n\n\
         class C(A):\n    def h(self):\n        return self.g()\n",
    )]);
    assert_eq!(inconsistent_classes(&indexed), []);
    assert_eq!(
        indexed.symbols_of("m.py", "return self.f()", "f"),
        [global("m/A#f().")]
    );
    assert_eq!(
        indexed.symbols_of("m.py", "return self.g()", "g"),
        [global("m/A#g().")]
    );
}

/// The code after a class statement sees that class, and not one before it with the same name.
#[test]
fn a_later_class_statement_replaces_the_class_before_it() {
    let text = "\
class Base:
    def f(self): pass
class Mix(Base):
    def f(self): pass
class X:
    def m(self): pass
class Y:
    def m(self): pass

class A(Base): pass
class A(A, Mix): pass
class B(A): pass
B().f()

class C(X): pass
class C(Y): pass
class D(C): pass
D().m()

def run():
    class H:
        def f(self): pass
    class H(Base): pass
    return H().f()

class K:
    def __init__(self):
        self.x = 1
class K:
    def x(self): pass
K().x
";
    let (_scratch, indexed) = index_files(&[("m.py", text)]);
    let at = |context, word| indexed.symbols_of("m.py", context, word);
    assert_eq!(inconsistent_classes(&indexed), []);
    // `A(A, Mix)` has the order `A`, the earlier `A`, `Mix`, `Base`.
    assert_eq!(at("B().f()", "f"), [global("m/Mix#f().")]);
    assert_eq!(at("D().m()", "m"), [global("m/Y#m().")]);
    assert_eq!(at("return H().f()", "f"), [global("m/Base#f().")]);
    assert_eq!(at("K().x", "x"), [global("m/K#x().")]);
}

/// A class of one branch does not take the members of the class of the other branch, and each has
/// its own bases.
#[test]
fn a_name_that_two_branches_declare_as_a_class_can_be_each_of_them() {
    let text = "\
class Base:
    def __init__(self, a): pass
    def f(self): pass
    def g(self): pass

if cond:
    class A(Base):
        def f(self): pass
else:
    class A:
        def __init__(self, a, b): pass
        def f(self): pass
        def g(self): pass

class B(A): pass

A(a=1).g()
B(a=2)
B.g
class M(A, Base): pass
M.g
";
    let (_scratch, indexed) = index_files(&[("m.py", text)]);
    let at = |context, word| indexed.symbols_of("m.py", context, word);
    let both = [global("m/A#g()."), global("m/Base#g().")];
    assert_eq!(at("A(a=1).g()", "g"), both);
    assert_eq!(at("B.g", "g"), both);
    // Beside another base, the engine follows no choice. It names nothing.
    assert!(at("M.g", "g").is_empty());
    assert!(at("A(a=1)", "a").is_empty());
    assert_eq!(indexed.report.references_ambiguous, 4);
}

/// A block that ends where its file ends is still only a block.
#[test]
fn a_module_keeps_the_import_that_a_nested_statement_can_replace() {
    let lib = "def x(): pass\n";
    let nested = "from lib import x\n\nif d:\n    if c:\n        def x(): pass\n    else:\n        def x(): pass";
    let (_scratch, indexed) = index_files(&[
        ("lib.py", lib),
        ("m.py", nested),
        ("n.py", "from m import x\nx()\n"),
    ]);
    assert!(indexed.symbols_of("n.py", "x()", "x").is_empty());
    assert_eq!(indexed.report.references_ambiguous, 2);
}

/// The start of the interpreter has loaded these modules, so no file of the project replaces them.
#[test]
fn a_project_file_does_not_replace_a_loaded_module() {
    let (_scratch, indexed) = index_files(&[
        ("sys.py", "argv = 1\n"),
        ("os.py", "sep = 1\n"),
        ("json.py", "def dumps(): pass\n"),
        (
            "m.py",
            "import sys, os, json\nsys.argv\nos.sep\njson.dumps()\n",
        ),
    ]);
    assert!(indexed.symbols_of("m.py", "sys.argv", "argv")[0].contains("python-stdlib"));
    assert!(indexed.symbols_of("m.py", "os.sep", "sep")[0].contains("python-stdlib"));
    assert_eq!(
        indexed.symbols_of("m.py", "json.dumps", "dumps"),
        [global("json/dumps().")]
    );
}

#[test]
fn a_metaclass_can_build_a_constructor_from_the_fields() {
    let text = "class Meta(type): pass\nclass Model(metaclass=Meta): pass\nclass U(Model):\n    name: str\nU(name=1)\n";
    let (_scratch, indexed) = index_files(&[("m.py", text)]);
    assert_eq!(
        indexed.symbols_of("m.py", "U(name", "name"),
        [global("m/U#name.")]
    );
}

/// Each declaration of a class is a class of its own. A subclass of a name that two branches declare
/// has the members of both. A later declaration in the same block replaces the one before it.
#[test]
fn a_subclass_has_the_members_of_each_class_that_its_base_can_be() {
    let lib = "\
class Base:
    def shared(self):
        pass


class Model:
    def save(self):
        pass
";
    let text = "\
from lib import Base, Model

if cond:
    class Kind(Base):
        def first(self):
            pass
else:
    class Kind(Base):
        def second(self):
            self.first(1)


class Sub(Kind):
    def go(self):
        self.first()
        self.second()
        self.shared()


Sub().second()


class Model(Model):
    def save(self):
        super().save()


class Root:
    def close(self):
        pass


class Doc(Root):
    def close(self):
        pass


class Doc(Doc):
    def close(self):
        super().close()
";
    let (_scratch, indexed) = index_files(&[("lib.py", lib), ("use.py", text)]);
    let at = |context, word| indexed.symbols_of("use.py", context, word);
    assert_eq!(at("self.first()", "first"), [global("use/Kind#first().")]);
    // The class of this branch does not have the member of the other one.
    assert!(at("self.first(1)", "first").is_empty());
    assert_eq!(
        at("Sub().second()", "second"),
        [global("use/Kind#second().")]
    );
    assert_eq!(
        at("self.shared()", "shared"),
        [global("lib/Base#shared().")]
    );
    // `Model(Model)` extends an imported class, which is another class.
    assert_eq!(at("super().save()", "save"), [global("lib/Model#save().")]);
    // `Doc(Doc)` extends the earlier `Doc`, which comes before `Root`.
    assert_eq!(at("super().close()", "close"), [global("use/Doc#close().")]);
}
