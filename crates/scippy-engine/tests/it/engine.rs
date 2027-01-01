//! The engine, one mechanism at a time. Each test builds a small project in memory, runs the
//! stages, and checks the outcome of chosen references.
//!
//! An answer is written as text: `a.py:name@3` is the declaration of `name` on line 3 of `a.py`,
//! `module a.py` is a module, `ambiguous [x | y]` lists the entities, and `unresolved reason`
//! gives the reason code.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use scippy_engine::{
    Grammar, Grammars, Inventory, LinkedFacts, Listing, Outcome, Pack, PackError, PackSource,
    RawFile, Target,
};
use scippy_model::{DeclKind, ProjectRelativePath, Role};

fn grammars() -> Grammars {
    Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE))
}

fn pack_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/python")
}

fn pack_source() -> PackSource {
    PackSource::read_dir(&pack_dir()).expect("the pack folder reads")
}

fn pack() -> Arc<Pack> {
    static PACK: OnceLock<Arc<Pack>> = OnceLock::new();
    let pack = PACK
        .get_or_init(|| Arc::new(Pack::load(&pack_source(), &grammars()).expect("the pack loads")));
    Arc::clone(pack)
}

/// One reference and its answer.
struct Row {
    path: String,
    text: String,
    answer: String,
    route: String,
    /// What a builtin is, when the answer is a builtin.
    builtin: Option<DeclKind>,
    role: Role,
    /// The class and the place in its head, when the reference names a base class.
    base: Option<(String, u32, bool)>,
}

/// The answers for every reference of a project.
struct Report {
    rows: Vec<Row>,
    losses: usize,
}

impl Report {
    /// The answer for the `nth` reference (from 1) with this text in this file.
    fn at(&self, path: &str, text: &str, nth: usize) -> &str {
        &self.row(path, text, nth).answer
    }

    fn row_of(&self, path: &str, text: &str, nth: usize) -> &Row {
        self.row(path, text, nth)
    }

    fn route(&self, path: &str, text: &str, nth: usize) -> &str {
        &self.row(path, text, nth).route
    }

    fn row(&self, path: &str, text: &str, nth: usize) -> &Row {
        self.rows
            .iter()
            .filter(|r| r.path == path && r.text == text)
            .nth(nth - 1)
            .unwrap_or_else(|| panic!("no reference {nth} of {text:?} in {path}"))
    }
}

fn raw(files: &[(&str, &str)]) -> Vec<RawFile> {
    files
        .iter()
        .map(|(path, text)| RawFile {
            path: ProjectRelativePath::new(path).expect("a project path"),
            bytes: text.as_bytes().to_vec(),
        })
        .collect()
}

fn render(linked: &LinkedFacts<'_>, outcome: &Outcome) -> String {
    let site = |id| {
        let d = linked.declaration(id).expect("a site is a declaration");
        let file = linked.file(id.file());
        let line = file.text()[..d.name_span.start as usize]
            .matches('\n')
            .count()
            + 1;
        format!(
            "{}:{}@{line}",
            linked.inventory().file(id.file()).path(),
            d.name
        )
    };
    let entity = |e: &scippy_engine::Entity| {
        e.sites()
            .iter()
            .map(|s| site(*s))
            .collect::<Vec<_>>()
            .join("+")
    };
    match outcome {
        Outcome::Resolved(Target::Entity(e)) => entity(e),
        Outcome::Resolved(Target::Module(f)) => {
            format!("module {}", linked.inventory().file(*f).path())
        }
        Outcome::Resolved(Target::Builtin(_)) => "builtin".to_owned(),
        Outcome::Resolved(Target::BuiltinMember { class, .. }) => format!("builtin of {class}"),
        Outcome::Resolved(Target::Outside(o)) => {
            let listing = match o.listing() {
                Listing::Listed => "listed",
                Listing::Unlisted => "unlisted",
            };
            let name = o.name().map_or(String::new(), |n| format!(":{n}"));
            format!("outside {listing} {}{name}", o.path().join("."))
        }
        Outcome::Ambiguous(c) => format!(
            "ambiguous [{}]",
            c.iter().map(entity).collect::<Vec<_>>().join(" | ")
        ),
        Outcome::Unresolved(reason) => format!("unresolved {}", reason.code()),
    }
}

fn run(files: &[(&str, &str)]) -> Report {
    run_with(pack(), files)
}

fn run_in_order(files: &[(&str, &str)], reverse_refs: bool) -> Report {
    let inventory = Inventory::new(pack(), raw(files)).expect("no path twice");
    let mut order: Vec<_> = inventory.ids().collect();
    order.reverse();
    let linked = LinkedFacts::link_in_order(
        inventory.parse().expect("every file parses"),
        &order,
        reverse_refs,
    );
    let mut rows = Vec::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let site = linked.site(id, one);
            rows.push(Row {
                path: inventory.file(id).path().to_string(),
                text: site.text.to_owned(),
                answer: render(&linked, one.outcome()),
                route: one.route().map_or("-", |r| r.code()).to_owned(),
                builtin: match one.outcome() {
                    Outcome::Resolved(Target::Builtin(kind)) => Some(*kind),
                    _ => None,
                },
                role: site.role,
                base: site.base.map(|b| {
                    let class = linked.declaration(b.class).expect("a class");
                    (class.name.to_owned(), b.index, b.arguments)
                }),
            });
        }
    }
    Report {
        rows,
        losses: linked.losses().len(),
    }
}

fn run_with(pack: Arc<Pack>, files: &[(&str, &str)]) -> Report {
    let inventory = Inventory::new(pack, raw(files)).expect("no path twice");
    let linked = LinkedFacts::link(inventory.parse().expect("every file parses"));
    let mut rows = Vec::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let site = linked.site(id, one);
            rows.push(Row {
                path: inventory.file(id).path().to_string(),
                text: site.text.to_owned(),
                answer: render(&linked, one.outcome()),
                route: one.route().map_or("-", |r| r.code()).to_owned(),
                builtin: match one.outcome() {
                    Outcome::Resolved(Target::Builtin(kind)) => Some(*kind),
                    _ => None,
                },
                role: site.role,
                base: site.base.map(|b| {
                    let class = linked.declaration(b.class).expect("a class");
                    (class.name.to_owned(), b.index, b.arguments)
                }),
            });
        }
    }
    Report {
        rows,
        losses: linked.losses().len(),
    }
}

mod packs {
    use super::*;

    fn load(table: &str, queries: &[(&str, &str)]) -> Result<Pack, PackError> {
        let source = PackSource {
            table: table.to_owned(),
            queries: queries
                .iter()
                .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
                .collect(),
            builtin_classes: None,
        };
        Pack::load(&source, &grammars())
    }

    const MINIMAL: &str = "[pack]\nid = \"t\"\nname = \"T\"\ngrammar = \"python\"\nextensions = [\".py\"]\nqueries = [\"q.scm\"]\n";
    const NAMES: &str = "(identifier) @reference\n(module) @scope\n";

    /// The real pack with one change in its table.
    fn changed_table(old: &str, new: &str) -> Result<Pack, PackError> {
        let source = pack_source();
        assert!(source.table.contains(old), "the pack table holds {old:?}");
        let table = source.table.replacen(old, new, 1);
        Pack::load(&PackSource { table, ..source }, &grammars())
    }

    /// The real pack with one query appended to a file.
    fn extra_query(extra: &str) -> Result<Pack, PackError> {
        let mut source = pack_source();
        source.queries[0].1.push_str(extra);
        Pack::load(&source, &grammars())
    }

    #[test]
    fn the_python_pack_loads() {
        let pack = pack();
        assert_eq!(pack.id(), "python");
    }

    #[test]
    fn a_minimal_pack_loads() {
        assert!(load(MINIMAL, &[("q.scm", NAMES)]).is_ok());
    }

    #[test]
    fn an_unknown_grammar_fails() {
        let table = MINIMAL.replace("python", "cobol");
        assert!(
            matches!(load(&table, &[("q.scm", NAMES)]), Err(PackError::UnknownGrammar(g)) if g == "cobol")
        );
    }

    #[test]
    fn a_query_that_does_not_compile_fails() {
        let error = load(MINIMAL, &[("q.scm", "(identifier @reference")])
            .err()
            .expect("must fail");
        assert!(
            matches!(error, PackError::Query { ref file, .. } if file == "q.scm"),
            "{error}"
        );
    }

    #[test]
    fn a_node_that_the_grammar_lacks_fails() {
        let error = load(MINIMAL, &[("q.scm", "(no_such_node) @reference")])
            .err()
            .expect("must fail");
        assert!(matches!(error, PackError::Query { .. }), "{error}");
    }

    #[test]
    fn an_error_names_the_query_file_that_holds_it() {
        let table = MINIMAL.replace("[\"q.scm\"]", "[\"q.scm\", \"r.scm\"]");
        for bad in ["(no_such_node) @reference", "(identifier) @surprise"] {
            let error = load(&table, &[("q.scm", NAMES), ("r.scm", bad)])
                .err()
                .expect("must fail");
            assert!(error.to_string().starts_with("r.scm: "), "{error}");
        }
    }

    #[test]
    fn an_unknown_capture_fails() {
        let error = load(MINIMAL, &[("q.scm", "(identifier) @surprise")])
            .err()
            .expect("must fail");
        assert!(
            error.to_string().contains("unknown capture @surprise"),
            "{error}"
        );
    }

    #[test]
    fn a_helper_capture_needs_no_declaration() {
        let with_helper = "(identifier) @_probe";
        let error = load(MINIMAL, &[("q.scm", with_helper)])
            .err()
            .expect("a helper alone states no rule");
        assert!(matches!(error, PackError::Rule { .. }), "{error}");
        let used = "((identifier) @reference @_probe (#not-eq? @_probe \"x\"))\n(module) @scope";
        assert!(load(MINIMAL, &[("q.scm", used)]).is_ok());
    }

    #[test]
    fn an_unknown_predicate_or_directive_fails() {
        for extra in [
            "((module) @scope (#surprise? @scope \"x\"))",
            "((module) @scope (#surprise! scope.members \"true\"))",
            "((module) @scope (#is? local.scope))",
            "((module) @scope (#adjacent? @scope))",
        ] {
            let error = extra_query(extra)
                .err()
                .unwrap_or_else(|| panic!("must fail: {extra}"));
            assert!(
                error.to_string().contains("unknown predicate or directive"),
                "{extra}: {error}"
            );
        }
    }

    #[test]
    fn a_grammar_reports_its_abi_range() {
        let grammar = Grammar::new(tree_sitter_python::LANGUAGE);
        grammar
            .check("python", "python", "compiled-in")
            .expect("the Python grammar loads");
        let error = scippy_engine::GrammarError {
            pack: "demo".into(),
            grammar: "demo_grammar".into(),
            source: "compiled-in",
            abi_version: 99,
            accepted_min: 13,
            accepted_max: 15,
            parseable: true,
        };
        let text = error.to_string();
        assert!(text.contains("demo") && text.contains("demo_grammar"));
        assert!(text.contains("13..=15") && text.contains("99"));
    }

    #[test]
    fn an_unknown_setting_fails() {
        let error = extra_query("((module) @scope (#set! scope.mystery \"true\"))")
            .err()
            .expect("must fail");
        assert!(error.to_string().contains("scope.mystery"), "{error}");
    }

    #[test]
    fn a_setting_with_a_bad_value_fails() {
        let error = extra_query("((module) @scope (#set! scope.members \"maybe\"))")
            .err()
            .expect("must fail");
        assert!(error.to_string().contains("scope.members"), "{error}");
        let error = extra_query(
            "((identifier) @name @definition.variable (#set! definition.receiver \"nobody\"))",
        )
        .err()
        .expect("must fail");
        assert!(error.to_string().contains("definition.receiver"), "{error}");
    }

    #[test]
    fn a_pattern_that_mixes_two_rules_fails() {
        let error = extra_query("((identifier) @reference @scope)")
            .err()
            .expect("must fail");
        assert!(error.to_string().contains("rules are mixed"), "{error}");
    }

    #[test]
    fn a_pattern_that_misses_a_needed_capture_fails() {
        let error = extra_query("(function_definition) @definition.function")
            .err()
            .expect("must fail");
        assert!(error.to_string().contains("@name"), "{error}");
    }

    #[test]
    fn a_capture_that_may_be_absent_cannot_be_required() {
        let error =
            extra_query("(function_definition name: (identifier)? @name) @definition.function")
                .err()
                .expect("must fail");
        assert!(error.to_string().contains("@name"), "{error}");
    }

    #[test]
    fn a_capture_that_the_rule_does_not_use_fails() {
        let error = extra_query(
            "(function_definition name: (identifier) @name @reference.member) @definition.function",
        )
        .err()
        .expect("must fail");
        assert!(
            error.to_string().contains("mixed") || error.to_string().contains("does not serve"),
            "{error}"
        );
    }

    #[test]
    fn a_query_file_that_the_table_does_not_list_fails() {
        let mut source = pack_source();
        source
            .queries
            .push(("extra.scm".to_owned(), "(identifier) @reference".to_owned()));
        assert!(
            matches!(Pack::load(&source, &grammars()), Err(PackError::UnlistedQuery(f)) if f == "extra.scm")
        );
    }

    #[test]
    fn a_query_file_that_the_pack_lacks_fails() {
        let mut source = pack_source();
        source.queries.pop();
        assert!(matches!(
            Pack::load(&source, &grammars()),
            Err(PackError::MissingQuery(_))
        ));
    }

    #[test]
    fn an_unknown_table_key_fails() {
        let error = changed_table("[names.builtins]", "[names.builtins]\nmystery = 1")
            .err()
            .expect("must fail");
        assert!(matches!(error, PackError::Table(_)), "{error}");
        let error = changed_table("[pack]", "[pack]\nmystery = 1")
            .err()
            .expect("must fail");
        assert!(matches!(error, PackError::Table(_)), "{error}");
    }

    #[test]
    fn an_unknown_step_fails() {
        let error = changed_table(
            "steps = [\"external\", \"roots\", \"package-parent\"]",
            "steps = [\"external\", \"nearby\"]",
        )
        .err()
        .expect("must fail");
        assert!(matches!(error, PackError::Table(_)), "{error}");
    }

    #[test]
    fn a_step_listed_twice_fails() {
        let error = changed_table(
            "steps = [\"external\", \"roots\", \"package-parent\"]",
            "steps = [\"roots\", \"roots\"]",
        )
        .err()
        .expect("must fail");
        assert!(matches!(error, PackError::Value(_)), "{error}");
    }

    #[test]
    fn a_template_without_a_place_fails() {
        let error = changed_table(
            "templates = [\"{path}.py\", \"{path}/__init__.py\"]",
            "templates = [\"fixed.py\"]",
        )
        .err()
        .expect("must fail");
        assert!(error.to_string().contains("{path}"), "{error}");
    }

    #[test]
    fn a_climb_mark_of_two_characters_fails() {
        let error = changed_table("climb = \".\"", "climb = \"..\"")
            .err()
            .expect("must fail");
        assert!(error.to_string().contains("climb"), "{error}");
    }

    #[test]
    fn a_bad_manifest_key_path_fails() {
        let error = changed_table(
            "\"tool.pytest.ini_options.pythonpath\",",
            "\"tool..pythonpath\",",
        )
        .err()
        .expect("must fail");
        assert!(error.to_string().contains("empty segment"), "{error}");
    }

    #[test]
    fn a_bad_argument_pick_fails() {
        let error = changed_table("Optional = \"0\"", "Optional = \"first\"")
            .err()
            .expect("must fail");
        assert!(error.to_string().contains("wrappers"), "{error}");
    }

    #[test]
    fn imports_without_a_paths_table_fail() {
        let source = pack_source();
        let start = source
            .table
            .find("# Module paths")
            .expect("the paths comment");
        let end = source
            .table
            .find("# Facts about written types")
            .expect("the types comment");
        let table = format!("{}{}", &source.table[..start], &source.table[end..]);
        let error = Pack::load(&PackSource { table, ..source }, &grammars())
            .err()
            .expect("must fail");
        assert!(
            matches!(error, PackError::Mismatch(m) if m.contains("[paths]")),
            "{error}"
        );
    }

    #[test]
    fn packing_without_its_type_names_fails() {
        let error = changed_table("[types.packing]", "[types.packing_unused]")
            .err()
            .expect("must fail");
        assert!(matches!(error, PackError::Table(_)), "{error}");
        let source = pack_source();
        let start = source
            .table
            .find("[types.packing]")
            .expect("the packing table");
        let end = source
            .table
            .find("# Written wrappers")
            .expect("the wrappers comment");
        let table = format!("{}{}", &source.table[..start], &source.table[end..]);
        let error = Pack::load(&PackSource { table, ..source }, &grammars())
            .err()
            .expect("must fail");
        assert!(
            matches!(error, PackError::Mismatch(m) if m.contains("packing")),
            "{error}"
        );
    }
}

mod scope {
    use super::*;

    #[test]
    fn an_import_binds_the_declaration_of_the_other_file() {
        let r = run(&[
            ("a.py", "def helper():\n    return 1\n"),
            ("b.py", "from a import helper\n\nhelper()\n"),
        ]);
        assert_eq!(r.at("b.py", "helper", 1), "a.py:helper@1");
        assert_eq!(r.at("b.py", "helper", 2), "a.py:helper@1");
        assert_eq!(r.route("b.py", "helper", 2), "import");
    }

    #[test]
    fn a_parameter_shadows_a_name_of_the_module() {
        let r = run(&[("m.py", "x = 1\ndef f(x):\n    return x\ny = x\n")]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@2");
        assert_eq!(r.at("m.py", "x", 2), "m.py:x@1");
    }

    #[test]
    fn the_names_of_a_class_body_are_hidden_from_its_methods() {
        let code = "class C:\n    n = 1\n    k = n\n    def m(self):\n        return n\nn = 2\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@2");
        assert_eq!(r.at("m.py", "n", 2), "m.py:n@6");
    }

    #[test]
    fn a_comprehension_has_its_own_scope() {
        let r = run(&[("m.py", "vals = [i for i in range(3)]\ni = 5\n")]);
        assert_eq!(r.at("m.py", "i", 1), "m.py:i@1");
    }

    #[test]
    fn a_builtin_is_a_builtin_and_an_unknown_name_has_no_binding() {
        let r = run(&[("m.py", "print(missing)\n")]);
        assert_eq!(r.at("m.py", "print", 1), "builtin");
        assert_eq!(r.at("m.py", "missing", 1), "unresolved no-binding");
    }

    #[test]
    fn a_global_statement_keeps_the_assignment_on_the_module_name() {
        let code = "count = 0\ndef bump():\n    global count\n    count = count + 1\n";
        let r = run(&[("m.py", code)]);
        for nth in 1..=3 {
            assert_eq!(
                r.at("m.py", "count", nth),
                "m.py:count@1",
                "reference {nth}"
            );
        }
    }

    #[test]
    fn a_star_import_brings_public_names_only() {
        let r = run(&[
            ("a.py", "def one():\n    pass\n_hidden = 1\n"),
            ("b.py", "from a import *\none()\n_hidden\n"),
        ]);
        assert_eq!(r.at("b.py", "one", 1), "a.py:one@1");
        assert_eq!(r.route("b.py", "one", 1), "glob");
        assert_eq!(r.at("b.py", "_hidden", 1), "unresolved glob-import-in-file");
    }

    #[test]
    fn a_default_value_reads_the_scope_around_the_function() {
        let code = "sync = 1\ndef work(sync=sync):\n    return sync\nf = lambda sync=sync: sync\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "sync", 1), "m.py:sync@1");
        assert_eq!(r.at("m.py", "sync", 2), "m.py:sync@2");
        assert_eq!(r.at("m.py", "sync", 3), "m.py:sync@1");
        assert_eq!(r.at("m.py", "sync", 4), "m.py:sync@4");
    }

    #[test]
    fn a_class_name_is_visible_in_the_head_of_a_method_and_not_in_its_body() {
        let code = "class C:\n    N = 1\n    def m(self, n=N) -> N:\n        return N\nN = 2\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "N", 1), "m.py:N@2");
        assert_eq!(r.at("m.py", "N", 2), "m.py:N@2");
        assert_eq!(r.at("m.py", "N", 3), "m.py:N@5");
    }

    #[test]
    fn a_function_is_not_bound_in_its_own_head() {
        let code = "class Store:\n    def list(self) -> list[int]:\n        return list()\n    def other(self) -> list[int]:\n        ...\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "list", 1), "builtin");
        assert_eq!(r.at("m.py", "list", 2), "builtin");
        assert_eq!(r.at("m.py", "list", 3), "m.py:list@2");
    }

    #[test]
    fn two_assignments_are_one_entity_with_two_sites() {
        let r = run(&[("m.py", "x = 1\nx = 2\nprint(x)\n")]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@1+m.py:x@2");
    }
}

mod paths {
    use super::*;

    #[test]
    fn a_dotted_import_names_each_module_of_the_path() {
        let r = run(&[
            ("pkg/__init__.py", "X = 1\n"),
            ("pkg/mod.py", "def f():\n    pass\n"),
            ("main.py", "import pkg.mod\n\npkg.mod.f()\n"),
        ]);
        assert_eq!(r.at("main.py", "pkg", 1), "module pkg/__init__.py");
        assert_eq!(r.at("main.py", "mod", 1), "module pkg/mod.py");
        assert_eq!(r.route("main.py", "mod", 1), "segment");
        assert_eq!(r.at("main.py", "mod", 2), "module pkg/mod.py");
        assert_eq!(r.at("main.py", "f", 1), "pkg/mod.py:f@1");
    }

    #[test]
    fn a_relative_import_climbs_from_the_importing_file() {
        let r = run(&[
            ("pkg/__init__.py", ""),
            ("pkg/b.py", "def fb():\n    pass\n"),
            ("pkg/c.py", "def g():\n    pass\n"),
            (
                "pkg/a.py",
                "from . import b\nfrom .c import g\n\nb.fb()\ng()\n",
            ),
        ]);
        assert_eq!(r.at("pkg/a.py", "b", 1), "module pkg/b.py");
        assert_eq!(r.at("pkg/a.py", "fb", 1), "pkg/b.py:fb@1");
        assert_eq!(r.at("pkg/a.py", "c", 1), "module pkg/c.py");
        assert_eq!(r.at("pkg/a.py", "g", 2), "pkg/c.py:g@1");
    }

    #[test]
    fn two_dots_climb_one_package() {
        let r = run(&[
            ("pkg/__init__.py", ""),
            ("pkg/top.py", "def t():\n    pass\n"),
            ("pkg/sub/__init__.py", ""),
            ("pkg/sub/leaf.py", "from ..top import t\nt()\n"),
        ]);
        assert_eq!(r.at("pkg/sub/leaf.py", "t", 1), "pkg/top.py:t@1");
    }

    #[test]
    fn a_standard_library_name_is_outside_the_project() {
        let r = run(&[("m.py", "import os\nfrom typing import List\nos.path\n")]);
        assert_eq!(r.at("m.py", "os", 1), "outside listed os");
        assert_eq!(r.at("m.py", "List", 1), "outside listed typing:List");
    }

    #[test]
    fn a_sibling_file_never_wins_over_the_standard_library() {
        let r = run(&[
            ("scripts/typing.py", "def helper():\n    pass\n"),
            ("scripts/run.py", "import typing\ntyping.helper()\n"),
        ]);
        assert_eq!(r.at("scripts/run.py", "typing", 1), "outside listed typing");
        assert_eq!(
            r.at("scripts/run.py", "helper", 1),
            "outside listed typing:helper"
        );
    }

    #[test]
    fn a_script_finds_the_file_beside_it() {
        let r = run(&[
            ("scripts/util.py", "def go():\n    pass\n"),
            ("scripts/run.py", "import util\nutil.go()\n"),
        ]);
        assert_eq!(r.at("scripts/run.py", "util", 1), "module scripts/util.py");
        assert_eq!(r.at("scripts/run.py", "go", 1), "scripts/util.py:go@1");
    }

    #[test]
    fn a_file_in_a_package_does_not_see_its_neighbor_by_the_bare_name() {
        let r = run(&[
            ("pkg/__init__.py", ""),
            ("pkg/util.py", "def go():\n    pass\n"),
            ("pkg/a.py", "import util\n"),
        ]);
        assert_eq!(r.at("pkg/a.py", "util", 1), "unresolved module-not-found");
    }

    #[test]
    fn a_declared_dependency_is_never_a_neighbor() {
        let files = [
            ("scripts/requests.py", "def get():\n    pass\n"),
            ("scripts/run.py", "import requests\n"),
        ];
        assert_eq!(
            run(&files).at("scripts/run.py", "requests", 1),
            "module scripts/requests.py"
        );
        let manifest = "[project]\nname = \"x\"\ndependencies = [\"Requests>=2\"]\n";
        let with_manifest = [files[0], files[1], ("pyproject.toml", manifest)];
        assert_eq!(
            run(&with_manifest).at("scripts/run.py", "requests", 1),
            "unresolved module-not-found"
        );
    }

    #[test]
    fn a_dependency_name_matches_the_import_name_in_any_spelling() {
        let manifest =
            "[project]\nname = \"x\"\ndependencies = [\"My-Pkg[extra]>=1; python_version>'3'\"]\n";
        let r = run(&[
            ("pyproject.toml", manifest),
            ("scripts/my_pkg.py", "x = 1\n"),
            ("scripts/run.py", "import my_pkg\n"),
        ]);
        assert_eq!(
            r.at("scripts/run.py", "my_pkg", 1),
            "unresolved module-not-found"
        );
    }

    #[test]
    fn a_declared_root_outside_the_project_is_ignored() {
        let manifest = "[tool.pytest.ini_options]\npythonpath = [\"../elsewhere\"]\n";
        let r = run(&[
            ("pyproject.toml", manifest),
            ("tests/test_a.py", "import app\n"),
        ]);
        assert_eq!(r.at("tests/test_a.py", "app", 1), "outside unlisted app");
    }

    #[test]
    fn the_source_layout_is_a_root() {
        let r = run(&[
            ("src/app/__init__.py", ""),
            ("src/app/core.py", "def run():\n    pass\n"),
            ("tests/test_core.py", "from app.core import run\nrun()\n"),
        ]);
        assert_eq!(
            r.at("tests/test_core.py", "run", 2),
            "src/app/core.py:run@1"
        );
    }

    fn app_files(root: &str) -> Vec<(String, String)> {
        vec![
            (format!("{root}/app/__init__.py"), String::new()),
            (
                format!("{root}/app/core.py"),
                "def run():\n    pass\n".to_owned(),
            ),
            (
                "tests/test_core.py".to_owned(),
                "from app.core import run\nrun()\n".to_owned(),
            ),
        ]
    }

    /// The project with a manifest. The answer for `run` in the test file.
    fn with_manifest(root: &str, manifest: &str) -> String {
        let mut files = app_files(root);
        files.push(("pyproject.toml".to_owned(), manifest.to_owned()));
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        run(&borrowed).at("tests/test_core.py", "run", 2).to_owned()
    }

    #[test]
    fn a_root_that_no_manifest_declares_is_not_searched() {
        assert_eq!(with_manifest("lib", ""), "unresolved module-not-found");
    }

    #[test]
    fn setuptools_declares_roots() {
        let found = "lib/app/core.py:run@1";
        assert_eq!(
            with_manifest(
                "lib",
                "[tool.setuptools.packages.find]\nwhere = [\"lib\"]\n"
            ),
            found
        );
        assert_eq!(
            with_manifest("lib", "[tool.setuptools.package-dir]\n\"\" = \"lib\"\n"),
            found
        );
    }

    #[test]
    fn pytest_and_other_tools_declare_roots() {
        let found = "lib/app/core.py:run@1";
        assert_eq!(
            with_manifest(
                "lib",
                "[tool.pytest.ini_options]\npythonpath = [\"lib\", \".\"]\n"
            ),
            found
        );
        assert_eq!(
            with_manifest("lib", "[tool.pdm.build]\npackage-dir = \"lib\"\n"),
            found
        );
        assert_eq!(
            with_manifest("lib", "[tool.maturin]\npython-source = \"lib\"\n"),
            found
        );
    }

    #[test]
    fn hatch_and_poetry_declare_packages() {
        let found = "lib/app/core.py:run@1";
        assert_eq!(
            with_manifest(
                "lib",
                "[tool.hatch.build.targets.wheel]\npackages = [\"lib/app\"]\n"
            ),
            found
        );
        assert_eq!(
            with_manifest(
                "lib",
                "[tool.poetry]\npackages = [{ include = \"app\", from = \"lib\" }]\n"
            ),
            found
        );
    }

    #[test]
    fn a_manifest_in_a_folder_declares_roots_below_it() {
        let r = run(&[
            (
                "sub/pyproject.toml",
                "[tool.setuptools.packages.find]\nwhere = [\"python\"]\n",
            ),
            ("sub/python/app/__init__.py", ""),
            ("sub/python/app/core.py", "def run():\n    pass\n"),
            ("tests/test_core.py", "from app.core import run\nrun()\n"),
        ]);
        assert_eq!(
            r.at("tests/test_core.py", "run", 2),
            "sub/python/app/core.py:run@1"
        );
    }

    #[test]
    fn a_manifest_that_is_not_valid_is_a_loss() {
        let r = run(&[("pyproject.toml", "[tool.pytest\n"), ("m.py", "x = 1\n")]);
        assert_eq!(r.losses, 1);
    }

    #[test]
    fn a_missing_module_and_a_missing_name_have_their_own_reasons() {
        let r = run(&[
            ("a.py", "x = 1\n"),
            ("b.py", "import nothing_here\nfrom a import missing\n"),
        ]);
        assert_eq!(
            r.at("b.py", "nothing_here", 1),
            "outside unlisted nothing_here"
        );
        assert_eq!(r.at("b.py", "missing", 1), "unresolved name-not-in-module");
    }

    #[test]
    fn an_import_loop_ends_unresolved() {
        let r = run(&[("a.py", "from b import x\n"), ("b.py", "from a import x\n")]);
        assert!(
            r.at("a.py", "x", 1).starts_with("unresolved"),
            "{}",
            r.at("a.py", "x", 1)
        );
    }

    #[test]
    fn a_package_init_can_bring_a_name_from_a_submodule() {
        let r = run(&[
            ("pkg/__init__.py", "from .impl import Tool\n"),
            ("pkg/impl.py", "class Tool:\n    pass\n"),
            ("main.py", "from pkg import Tool\nTool()\n"),
        ]);
        assert_eq!(r.at("main.py", "Tool", 2), "pkg/impl.py:Tool@1");
    }
}

mod types {
    use super::*;

    #[test]
    fn a_written_parameter_type_gives_the_members() {
        let code = "class Dog:\n    def bark(self):\n        pass\ndef f(d: Dog):\n    d.bark()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "bark", 1), "m.py:bark@2");
        assert_eq!(r.route("m.py", "bark", 1), "typed");
    }

    #[test]
    fn a_declared_return_type_and_a_constructor_call_give_the_members() {
        let code = "class Dog:\n    def bark(self): ...\ndef make() -> Dog:\n    return Dog()\nmake().bark()\nd = Dog()\nd.bark()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "bark", 1), "m.py:bark@2");
        assert_eq!(r.at("m.py", "bark", 2), "m.py:bark@2");
    }

    #[test]
    fn the_engine_never_infers_a_return_type_from_a_body() {
        let code =
            "class Dog:\n    def bark(self): ...\ndef make():\n    return Dog()\nmake().bark()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "bark", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn the_engine_does_not_solve_a_type_variable() {
        let code = "from typing import TypeVar\nclass Dog:\n    def bark(self): ...\nT = TypeVar(\"T\")\ndef same(x: T) -> T:\n    return x\nsame(Dog()).bark()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "bark", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn a_field_that_the_constructor_sets_has_the_type_of_its_value() {
        let code = "class Engine:\n    def start(self): ...\nclass Car:\n    def __init__(self):\n        self.engine = Engine()\n    def go(self):\n        self.engine.start()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "start", 1), "m.py:start@2");
        assert_eq!(r.at("m.py", "engine", 1), "m.py:engine@5");
        assert_eq!(r.route("m.py", "engine", 1), "typed");
    }

    #[test]
    fn declared_bases_give_inherited_members_and_super() {
        let code = "class Base:\n    def hello(self): ...\nclass Child(Base):\n    def run(self):\n        self.hello()\n        super().hello()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "hello", 1), "m.py:hello@2");
        assert_eq!(r.at("m.py", "hello", 2), "m.py:hello@2");
    }

    #[test]
    fn an_external_base_can_hold_any_member() {
        let code = "import ext\nclass C(ext.Base):\n    def m(self):\n        self.x()\nclass D(object):\n    def m(self):\n        self.x()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(
            r.at("m.py", "x", 1),
            "unresolved member-may-be-in-external-base"
        );
        assert_eq!(r.at("m.py", "x", 2), "unresolved member-not-found");
    }

    #[test]
    fn a_test_of_the_type_narrows_a_name() {
        let code = "class A:\n    def only_a(self): ...\ndef f(x):\n    if isinstance(x, A):\n        x.only_a()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "only_a", 1), "m.py:only_a@2");
    }

    #[test]
    fn a_loop_over_a_written_container_yields_its_element_type() {
        let code = "class Item:\n    def price(self): ...\ndef total(items: list[Item]):\n    for it in items:\n        it.price()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "price", 1), "m.py:price@2");
    }

    #[test]
    fn a_with_block_binds_the_result_of_the_enter_member() {
        let code = "class Conn:\n    def send(self): ...\nclass Pool:\n    def __enter__(self) -> Conn: ...\ndef f(p: Pool):\n    with p as c:\n        c.send()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "send", 1), "m.py:send@2");
    }

    #[test]
    fn an_unpacked_tuple_gives_the_type_of_each_position() {
        let code = "class A:\n    def a(self): ...\nclass B:\n    def b(self): ...\ndef pair() -> tuple[A, B]: ...\nx, y = pair()\ny.b()\nx.a()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "b", 1), "m.py:b@4");
        assert_eq!(r.at("m.py", "a", 1), "m.py:a@2");
    }

    #[test]
    fn a_property_gives_its_written_type() {
        let code = "class Big:\n    def grow(self): ...\nclass W:\n    @property\n    def size(self) -> Big: ...\ndef f(w: W):\n    w.size.grow()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "grow", 1), "m.py:grow@2");
    }

    #[test]
    fn an_awaited_call_gives_the_declared_type_of_an_async_function() {
        let code = "class R:\n    def done(self): ...\nasync def fetch() -> R: ...\nasync def main():\n    (await fetch()).done()\n    fetch().done()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "done", 1), "m.py:done@2");
        assert_eq!(r.at("m.py", "done", 2), "unresolved receiver-unknown");
    }

    #[test]
    fn a_union_type_is_ambiguous_and_an_optional_type_is_not() {
        let code = "from typing import Optional\nclass A:\n    def go(self): ...\nclass B:\n    def go(self): ...\ndef f(x: A | B, y: Optional[A]):\n    x.go()\n    y.go()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "go", 1), "ambiguous [m.py:go@3 | m.py:go@5]");
        assert_eq!(r.at("m.py", "go", 2), "m.py:go@3");
        // The route says that the object has several types, and not that the candidates compete.
        assert_eq!(r.route("m.py", "go", 1), "union");
        assert_eq!(r.route("m.py", "go", 2), "typed");
    }

    #[test]
    fn a_name_that_two_branches_declare_is_no_union() {
        let code =
            "import sys\nif sys.argv:\n    from a import f\nelse:\n    from b import f\nf()\n";
        let r = run(&[
            ("a.py", "def f(): ...\n"),
            ("b.py", "def f(): ...\n"),
            ("m.py", code),
        ]);
        assert_eq!(r.at("m.py", "f", 3), "ambiguous [a.py:f@1 | b.py:f@1]");
        assert_eq!(r.route("m.py", "f", 3), "import");
    }

    #[test]
    fn a_forward_reference_and_the_self_type_name_the_class() {
        let code = "from typing import Self\nclass A:\n    def go(self): ...\n    def clone(self) -> Self: ...\ndef f(x: \"A\"):\n    x.go()\n    A().clone().go()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "go", 1), "m.py:go@3");
        assert_eq!(r.at("m.py", "go", 2), "m.py:go@3");
    }

    #[test]
    fn a_typed_star_parameter_holds_a_tuple_and_a_typed_double_star_parameter_a_mapping() {
        let code = "class A:\n    def go(self): ...\ndef f(*args: A, **kwargs: A):\n    for a in args:\n        a.go()\n    args[0].go()\n    kwargs[\"k\"].go()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "args", 1), "m.py:args@3");
        assert_eq!(r.at("m.py", "go", 1), "m.py:go@2");
        assert_eq!(r.at("m.py", "go", 2), "m.py:go@2");
        assert_eq!(r.at("m.py", "go", 3), "m.py:go@2");
        assert_eq!(r.at("m.py", "kwargs", 1), "m.py:kwargs@3");
    }

    #[test]
    fn an_untyped_star_parameter_is_a_name_with_no_type() {
        let code = "def f(*args, **kwargs):\n    args[0].go()\n    kwargs\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "args", 1), "m.py:args@1");
        assert_eq!(r.at("m.py", "go", 1), "unresolved receiver-unknown");
    }
}

mod keywords {
    use super::*;

    #[test]
    fn a_keyword_names_a_parameter_of_the_function() {
        let r = run(&[(
            "m.py",
            "def f(alpha, beta):\n    pass\nf(beta=1)\nf(gamma=1)\n",
        )]);
        assert_eq!(r.at("m.py", "beta", 1), "m.py:beta@1");
        assert_eq!(r.route("m.py", "beta", 1), "keyword");
        assert_eq!(
            r.at("m.py", "gamma", 1),
            "unresolved keyword-not-a-parameter"
        );
    }

    #[test]
    fn a_parameter_that_collects_keywords_takes_no_keyword_by_its_own_name() {
        let code =
            "def f(**opts):\n    pass\nf(opts=1)\ndef g(**opts: int):\n    pass\ng(opts=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "opts", 1), "unresolved keyword-collected");
        assert_eq!(r.at("m.py", "opts", 2), "unresolved keyword-collected");
    }

    #[test]
    fn a_parameter_that_collects_positional_arguments_takes_no_keyword() {
        let code = "def f(*args):\n    pass\nf(args=1)\ndef g(*args: int):\n    pass\ng(args=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(
            r.at("m.py", "args", 1),
            "unresolved keyword-not-a-parameter"
        );
        assert_eq!(
            r.at("m.py", "args", 2),
            "unresolved keyword-not-a-parameter"
        );
    }

    #[test]
    fn a_normal_parameter_wins_over_the_collecting_one() {
        let code = "def f(a, *args, key, **extra):\n    pass\nf(a=1, key=2, other=3)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "a", 1), "m.py:a@1");
        assert_eq!(r.at("m.py", "key", 1), "m.py:key@1");
        assert_eq!(r.at("m.py", "other", 1), "unresolved keyword-collected");
    }

    #[test]
    fn a_keyword_that_a_constructor_collects_has_no_parameter_of_its_own() {
        let code = "class C:\n    def __init__(self, **opts):\n        pass\nC(opts=1, more=2)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "opts", 1), "unresolved keyword-collected");
        assert_eq!(r.at("m.py", "more", 1), "unresolved keyword-collected");
    }

    #[test]
    fn a_keyword_to_a_callee_that_is_unknown_says_so() {
        let code = "import os\nunknown(a=1)\nos.path.join(sep=1)\ndef h(p):\n    p(b=1)\nimport ext\nclass P(ext.Base): ...\nP(z=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "a", 1), "unresolved callee-unknown");
        assert_eq!(r.at("m.py", "sep", 1), "unresolved callee-unknown");
        assert_eq!(r.at("m.py", "b", 1), "unresolved callee-unknown");
        assert_eq!(r.at("m.py", "z", 1), "unresolved callee-unknown");
    }

    #[test]
    fn a_keyword_to_a_known_callee_with_no_such_parameter_says_so() {
        let code = "def f(x):\n    pass\nf(y=1)\nclass C:\n    def __init__(self):\n        pass\nC(z=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "y", 1), "unresolved keyword-not-a-parameter");
        assert_eq!(r.at("m.py", "z", 1), "unresolved keyword-not-a-parameter");
    }

    #[test]
    fn a_keyword_of_a_class_call_names_a_parameter_of_the_constructor() {
        let r = run(&[(
            "m.py",
            "class C:\n    def __init__(self, size):\n        pass\nC(size=1)\n",
        )]);
        assert_eq!(r.at("m.py", "size", 1), "m.py:size@2");
    }

    #[test]
    fn a_decorated_class_with_no_constructor_takes_keywords_for_its_fields() {
        let r = run(&[("m.py", "@model\nclass P:\n    x: int = 0\nP(x=1)\n")]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@3");
    }

    #[test]
    fn a_plain_class_with_no_constructor_takes_no_keyword() {
        let r = run(&[("m.py", "class P:\n    x: int = 0\nP(x=1)\n")]);
        assert_eq!(r.at("m.py", "x", 1), "unresolved keyword-not-a-parameter");
    }

    #[test]
    fn behind_an_external_base_only_a_written_field_counts() {
        let code = "import ext\nclass P(ext.Base):\n    x: int\n    y = 1\nP(x=1, y=2)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@3");
        assert_eq!(r.at("m.py", "y", 1), "unresolved callee-unknown");
    }
}

mod stages {
    use super::*;

    #[test]
    fn an_inventory_refuses_two_files_with_one_path() {
        let error = Inventory::new(pack(), raw(&[("a.py", "x = 1\n"), ("a.py", "x = 2\n")]))
            .err()
            .expect("must fail");
        assert_eq!(error.0.as_str(), "a.py");
    }

    #[test]
    fn an_inventory_holds_the_files_that_the_pack_claims_in_path_order() {
        let inventory = Inventory::new(
            pack(),
            raw(&[("b.py", ""), ("notes.txt", "x"), ("a.py", "")]),
        )
        .expect("builds");
        let paths: Vec<String> = inventory
            .ids()
            .map(|id| inventory.file(id).path().to_string())
            .collect();
        assert_eq!(paths, ["a.py", "b.py"]);
        assert_eq!(
            inventory
                .id_of("b.py")
                .map(|id| inventory.file(id).path().to_string()),
            Some("b.py".to_owned())
        );
        assert_eq!(inventory.id_of("notes.txt"), None);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_a_loss_and_not_in_the_inventory() {
        let files = vec![RawFile {
            path: ProjectRelativePath::new("bad.py").expect("a path"),
            bytes: vec![0xff, 0xfe, b'x'],
        }];
        let inventory = Inventory::new(pack(), files).expect("builds");
        assert!(inventory.is_empty());
        assert_eq!(inventory.losses().len(), 1);
    }

    #[test]
    fn a_parsed_file_binds_its_text_hash_and_id() {
        let inventory = Inventory::new(pack(), raw(&[("a.py", "x = 1\n"), ("b.py", "y = 2\n")]))
            .expect("builds");
        let parsed = inventory.parse().expect("parses");
        for id in inventory.ids() {
            let file = parsed.get(id);
            assert_eq!(file.id(), id);
            assert_eq!(file.text(), inventory.file(id).text().as_ref());
            assert_eq!(file.sha256(), inventory.file(id).sha256());
        }
        assert_eq!(
            parsed.get(inventory.id_of("a.py").expect("a")).sha256(),
            scippy_model::sha256_hex(b"x = 1\n")
        );
    }

    #[test]
    fn each_reference_has_one_outcome_and_an_ambiguous_one_has_two_candidates() {
        let code = "class A:\n    def go(self): ...\nclass B:\n    def go(self): ...\ndef f(x: A | B):\n    x.go()\n    print(zzz)\n";
        let inventory = Inventory::new(pack(), raw(&[("m.py", code)])).expect("builds");
        let linked = LinkedFacts::link(inventory.parse().expect("parses"));
        let id = inventory.id_of("m.py").expect("m");
        let outcomes = linked.references(id);
        assert_eq!(outcomes.len(), linked.file(id).facts().reference_count());
        let mut seen = std::collections::HashSet::new();
        for one in outcomes {
            assert!(seen.insert(one.reference()), "a reference has one outcome");
            if let Outcome::Ambiguous(candidates) = one.outcome() {
                assert!(candidates.len() >= 2);
            }
        }
    }

    #[test]
    fn a_syntax_error_is_a_loss() {
        let losses = |code: &str| {
            let inventory = Inventory::new(pack(), raw(&[("a.py", code)])).expect("builds");
            LinkedFacts::link(inventory.parse().expect("parses"))
                .losses()
                .len()
        };
        assert_eq!(losses("x = 1\n"), 0);
        assert_eq!(losses("def (:\n"), 1);
    }
}

/// Bindings that reach different places are never one answer.
mod bindings {
    use super::*;

    #[test]
    fn two_imports_of_one_name_from_two_files_are_two_entities() {
        let r = run(&[
            ("a.py", "def f(x):\n    return x\n"),
            ("b.py", "def f(y):\n    return y\n"),
            (
                "t.py",
                "try:\n    from a import f\nexcept ImportError:\n    from b import f\n\nf(1)\n",
            ),
        ]);
        assert_eq!(r.at("t.py", "f", 1), "a.py:f@1");
        assert_eq!(r.at("t.py", "f", 2), "b.py:f@1");
        assert_eq!(r.at("t.py", "f", 3), "ambiguous [a.py:f@1 | b.py:f@1]");
    }

    #[test]
    fn two_imports_that_reach_one_entity_are_one_entity() {
        let r = run(&[
            ("a.py", "def f(x):\n    return x\n"),
            ("t.py", "from a import f\nfrom a import f\nf(1)\n"),
        ]);
        assert_eq!(r.at("t.py", "f", 3), "a.py:f@1");
    }

    const FALLBACK: &str = "try:\n    from yaml import load\nexcept ImportError:\n    def load(s):\n        return s\n\nload(1)\n";

    #[test]
    fn a_fallback_beside_an_import_from_outside_is_not_certain() {
        let r = run(&[
            ("ext.py", FALLBACK),
            ("useext.py", "from ext import load\n\nload(2)\n"),
        ]);
        assert_eq!(r.at("ext.py", "load", 1), "outside unlisted yaml:load");
        assert_eq!(r.at("ext.py", "load", 2), "unresolved partly-outside");
        assert_eq!(r.at("useext.py", "load", 1), "unresolved partly-outside");
        assert_eq!(r.at("useext.py", "load", 2), "unresolved partly-outside");
    }

    #[test]
    fn a_module_and_a_declaration_under_one_name_conflict() {
        let r = run(&[
            ("a.py", "x = 1\n"),
            (
                "t.py",
                "try:\n    import a as m\nexcept ImportError:\n    m = 1\nprint(m)\n",
            ),
        ]);
        assert_eq!(r.at("t.py", "m", 2), "unresolved conflicting-bindings");
    }
}

mod class_order {
    use super::*;

    const DIAMOND: &str = "class A:\n    def m(self): ...\nclass B(A): ...\nclass C(A):\n    def m(self): ...\nclass D(B, C): ...\n\ndef g(d: D):\n    d.m()\n";

    #[test]
    fn the_c3_order_puts_the_override_of_a_later_base_before_the_shared_root() {
        let r = run(&[("diamond.py", DIAMOND)]);
        assert_eq!(r.at("diamond.py", "m", 1), "diamond.py:m@5");
    }

    #[test]
    fn super_walks_the_order_after_the_class() {
        let code = "class A:\n    def m(self): ...\nclass C(A):\n    def m(self): ...\nclass B(A): ...\nclass D(B, C):\n    def go(self):\n        super().m()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@4");
    }

    const INCONSISTENT: &str = "class A:\n    def m(self): ...\nclass B:\n    def m(self): ...\nclass X(A, B): ...\nclass Y(B, A): ...\nclass Z(X, Y): ...\n\ndef g(z: Z):\n    z.m()\n";

    #[test]
    fn an_inconsistent_hierarchy_has_no_order() {
        let r = run(&[("m.py", INCONSISTENT)]);
        assert_eq!(r.route("m.py", "m", 1), "unordered");
    }

    #[test]
    fn a_name_that_no_order_is_needed_for_stays_what_it_is() {
        let code = format!("{INCONSISTENT}    z.n\n    z.own()\n");
        let code = code.replace(
            "class Z(X, Y): ...",
            "class Z(X, Y):\n    def own(self): ...",
        );
        let r = run(&[("m.py", &code)]);
        // No class declares `n`, so the order would choose nothing.
        assert_eq!(r.at("m.py", "n", 1), "unresolved no-class-order");
        // The class itself comes first in any order.
        assert_eq!(r.at("m.py", "own", 1), "m.py:own@8");
    }

    #[test]
    fn the_pack_can_ask_for_the_depth_first_order_when_the_hierarchy_is_inconsistent() {
        let source = pack_source();
        let old = "inconsistent_order = \"no-order\"";
        assert!(source.table.contains(old));
        let table = source
            .table
            .replacen(old, "inconsistent_order = \"depth-first\"", 1);
        let pack =
            Arc::new(Pack::load(&PackSource { table, ..source }, &grammars()).expect("loads"));
        let r = run_with(pack, &[("m.py", INCONSISTENT)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@2");
    }

    #[test]
    fn a_base_outside_the_project_that_comes_first_may_hold_the_member() {
        let code = "import ext\nclass A:\n    def m(self): ...\nclass P(ext.Base, A): ...\nclass Q(A, ext.Base): ...\ndef g(p: P, q: Q):\n    p.m()\n    q.m()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(
            r.at("m.py", "m", 1),
            "unresolved member-may-be-in-external-base"
        );
        assert_eq!(r.at("m.py", "m", 2), "m.py:m@3");
    }

    #[test]
    fn a_class_that_names_itself_as_a_base_still_finds_its_own_members() {
        let code = "class A(A):\n    def m(self): ...\n    def n(self): ...\ndef g(a: A):\n    a.m()\n    a.zz()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@2");
        assert_eq!(
            r.at("m.py", "zz", 1),
            "unresolved member-may-be-in-external-base"
        );
    }
}

mod augmented_assignment {
    use super::*;

    #[test]
    fn an_augmented_assignment_to_a_member_declares_no_field() {
        let code = "class A:\n    def __init__(self):\n        self.n = 0\nclass B(A):\n    def go(self):\n        self.n += 1\n        return self.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@3");
        assert_eq!(r.at("m.py", "n", 2), "m.py:n@3");
    }

    #[test]
    fn an_augmented_assignment_in_a_nested_function_declares_no_field() {
        let code = "class Base:\n    def __init__(self):\n        self.n = 0\nclass Sub(Base):\n    def go(self):\n        def cb(a):\n            self.n += a\n        return cb\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@3");
    }

    #[test]
    fn an_augmented_assignment_to_a_plain_name_makes_it_local() {
        let code = "x = 1\ndef f():\n    x += 1\n    return x\ndef g():\n    global x\n    x += 1\n    return x\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@3");
        assert_eq!(r.at("m.py", "x", 3), "m.py:x@1");
        assert_eq!(r.at("m.py", "x", 4), "m.py:x@1");
    }
}

mod limits {
    use super::*;

    #[test]
    fn a_chain_of_assignments_within_the_budget_resolves_and_one_over_reports_the_limit() {
        let mut code = String::from("class A:\n    def m(self): ...\nx0 = A()\n");
        for i in 1..=60 {
            code.push_str(&format!("x{i} = x{}\n", i - 1));
        }
        code.push_str("x60.m()\nx3.m()\n");
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@2");
        assert_eq!(r.at("m.py", "m", 2), "m.py:m@2");

        let mut deep = String::from("class A:\n    def m(self): ...\nx0 = A()\n");
        for i in 1..=400 {
            deep.push_str(&format!("x{i} = x{}\n", i - 1));
        }
        deep.push_str("x400.m()\n");
        let r = run(&[("m.py", &deep)]);
        assert_eq!(r.at("m.py", "m", 1), "unresolved too-deep");
    }

    /// A name with thousands of declarations. Each use before them can mean all of them, so the
    /// time grows with uses times declarations, and no faster. It took minutes when each
    /// declaration was compared with each other one. Four times the declarations take about four
    /// times the time, and sixteen times with such a comparison. A busy machine slows both runs,
    /// so the test compares them and sets no limit of its own. The answers are read without
    /// [`run`], which writes each of them as text.
    #[test]
    fn a_name_of_thousands_of_classes_resolves_in_time() {
        // The time to link, and for each use of `m` the number of declarations that it can mean.
        let timed = |classes: usize| {
            let class = "class A:\n    def m(self): ...\n";
            let code = [class, &"A().m\n".repeat(50), &class.repeat(classes)].concat();
            let start = std::time::Instant::now();
            let inventory = Inventory::new(pack(), raw(&[("m.py", &code)])).expect("one path");
            let linked = LinkedFacts::link(inventory.parse().expect("the file parses"));
            let time = start.elapsed();
            let file = inventory.ids().next().expect("one file");
            let members: Vec<usize> = linked
                .references(file)
                .iter()
                .filter(|one| linked.site(file, one).text == "m")
                .map(|one| match one.outcome() {
                    Outcome::Ambiguous(candidates) => candidates.iter().count(),
                    other => panic!("{other:?}"),
                })
                .collect();
            (time, members)
        };
        let (small, _) = timed(750);
        let (time, members) = timed(3000);
        println!("{small:?} {time:?}");
        assert!(time < small * 10, "{small:?} for 750, {time:?} for 3000");
        assert_eq!(members, [3001; 50]);
    }

    #[test]
    fn a_hierarchy_within_the_budget_resolves_and_one_over_reports_the_limit() {
        let mut code = String::from("class C0:\n    def m(self): ...\n");
        for i in 1..=60 {
            code.push_str(&format!("class C{i}(C{}): ...\n", i - 1));
        }
        code.push_str("def g(a: C60, b: C3):\n    a.m()\n    b.m()\n");
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@2");
        assert_eq!(r.at("m.py", "m", 2), "m.py:m@2");

        let mut deep = String::from("class C0:\n    def m(self): ...\n");
        for i in 1..=400 {
            deep.push_str(&format!("class C{i}(C{}): ...\n", i - 1));
        }
        deep.push_str("def g(a: C400, b: C3):\n    a.m()\n    b.m()\n");
        let r = run(&[("m.py", &deep)]);
        assert_eq!(r.at("m.py", "m", 1), "unresolved too-deep");
        assert_eq!(r.at("m.py", "m", 2), "m.py:m@2");
    }

    #[test]
    fn the_order_of_the_questions_does_not_change_an_answer_or_a_limit() {
        let mut code = String::from("class A:\n    def m(self): ...\nx0 = A()\n");
        for i in 1..=300 {
            code.push_str(&format!("x{i} = x{}\n", i - 1));
        }
        code.push_str("x300.m()\nx3.m()\n");
        let forward = run_in_order(&[("m.py", &code)], false);
        let backward = run_in_order(&[("m.py", &code)], true);
        let key = |r: &Report| {
            let mut rows: Vec<_> = r
                .rows
                .iter()
                .map(|row| (row.text.clone(), row.answer.clone(), row.route.clone()))
                .collect();
            rows.sort();
            rows
        };
        assert_eq!(key(&forward), key(&backward));
        assert_eq!(forward.at("m.py", "m", 1), "unresolved too-deep");
        assert_eq!(forward.at("m.py", "m", 2), "m.py:m@2");
    }

    #[test]
    fn a_chain_of_re_exports_of_any_length_resolves() {
        let mut files = vec![("m0.py".to_owned(), "x = 1\n".to_owned())];
        for i in 1..=40 {
            files.push((format!("m{i}.py"), format!("from m{} import x\n", i - 1)));
        }
        files.push((
            "use.py".to_owned(),
            "from m40 import x\nfrom m2 import x as y\n".to_owned(),
        ));
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let r = run(&borrowed);
        assert_eq!(r.at("use.py", "x", 1), "m0.py:x@1");
        assert_eq!(r.at("use.py", "x", 2), "m0.py:x@1");
    }

    #[test]
    fn a_name_that_two_modules_import_from_each_other_is_an_import_cycle() {
        let r = run(&[
            ("a.py", "from b import x\n"),
            ("b.py", "from a import x\n"),
            ("c.py", "from a import x\n"),
        ]);
        assert_eq!(r.at("a.py", "x", 1), "unresolved cyclic");
        assert_eq!(r.at("c.py", "x", 1), "unresolved cyclic");
    }

    #[test]
    fn a_package_that_imports_its_own_submodule_by_name_finds_the_submodule() {
        let r = run(&[
            ("pkg/__init__.py", "from . import sub\n"),
            ("pkg/sub.py", "x = 1\n"),
            ("u.py", "from pkg import sub\n"),
        ]);
        assert_eq!(r.at("pkg/__init__.py", "sub", 1), "module pkg/sub.py");
        assert_eq!(r.at("u.py", "sub", 1), "module pkg/sub.py");
    }

    #[test]
    fn a_star_import_cycle_binds_no_name_of_its_own() {
        let r = run(&[
            ("a.py", "from b import *\nlen\n"),
            ("b.py", "from a import *\n"),
            ("c.py", "from a import q\n"),
        ]);
        assert_eq!(r.at("c.py", "q", 1), "unresolved name-not-in-module");
        assert_eq!(r.at("a.py", "len", 1), "builtin");
    }

    #[test]
    fn a_name_that_a_global_statement_rebinds_keeps_the_reference_of_its_import() {
        let code = "x = 1\n\ndef h():\n    global x\n    import os as x\n    return x\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@1");
        assert_eq!(r.at("m.py", "x", 2), "m.py:x@1");
        assert_eq!(r.at("m.py", "x", 3), "m.py:x@1");
    }
}

mod receivers {
    use super::*;

    #[test]
    fn the_class_argument_of_a_class_method_declares_a_class_member() {
        let code = "class Base:\n    x = 1\nclass T(Base):\n    @classmethod\n    def setup(cls):\n        cls.x = 2\n    def go(self):\n        return self.x\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@6");
    }

    #[test]
    fn the_first_parameter_of_a_method_is_the_receiver_under_any_name() {
        let code = "class A:\n    def put(this):\n        this.n = 1\n    def get(me):\n        return me.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@3");
    }

    #[test]
    fn a_nested_function_uses_the_receiver_of_the_method_around_it() {
        let code = "class A:\n    def m(self):\n        def inner():\n            self.v = 1\n        return self.v\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "v", 1), "m.py:v@4");
    }

    #[test]
    fn a_static_method_has_no_receiver() {
        let code = "class A:\n    @staticmethod\n    def s(self):\n        self.w = 1\n    def m(self):\n        return self.w\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "w", 1), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "w", 2), "unresolved member-not-found");
    }

    #[test]
    fn a_nested_function_whose_first_parameter_is_not_a_receiver_declares_nothing() {
        let code = "class A:\n    def m(self):\n        def inner(self, other):\n            self.z = 1\n        return self.z\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "z", 1), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "z", 2), "unresolved member-not-found");
    }

    #[test]
    fn a_typed_receiver_is_still_a_receiver() {
        let code = "class A:\n    def put(self: \"A\"):\n        self.n = 1\n    def get(self):\n        return self.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@3");
    }

    #[test]
    fn a_comment_before_the_first_parameter_does_not_hide_the_receiver() {
        let code = "class A:\n    def put(  # note\n        self,\n        other,\n    ):\n        self.n = 1\n    def get(\n        self,  # first\n        # about other\n        other,\n    ):\n        return self.n, other.k\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@6");
        assert_eq!(r.at("m.py", "k", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn a_member_of_the_receiver_that_no_class_declares_is_not_found() {
        let code = "class A:\n    def m(self):\n        return self.nothing\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "nothing", 1), "unresolved member-not-found");
    }
}

mod class_heads {
    use super::*;

    #[test]
    fn the_bases_of_a_class_read_the_scope_around_it() {
        let code = "class date:\n    pass\nclass datetime(date):\n    def date(self): ...\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "date", 1), "m.py:date@1");
    }

    #[test]
    fn the_keywords_of_a_class_read_the_scope_around_it() {
        let code = "class Meta(type): ...\nclass C(object, metaclass=Meta):\n    Meta = 1\n    other = Meta\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "Meta", 1), "m.py:Meta@1");
        assert_eq!(r.at("m.py", "Meta", 2), "m.py:Meta@3");
    }
}

mod order_in_text {
    use super::*;

    /// The root node of the tree starts after the blank lines.
    #[test]
    fn blank_lines_at_the_top_do_not_hide_the_names_of_a_module() {
        let user = "\n\nimport m\nfrom m import x\ny = m.x\n";
        let r = run(&[("m.py", "\n\n\nx = 1\n"), ("use.py", user)]);
        assert_eq!(r.at("use.py", "x", 1), "m.py:x@4");
        assert_eq!(r.at("use.py", "x", 2), "m.py:x@4");
    }

    #[test]
    fn a_class_body_that_reads_its_own_name_before_binding_it_reads_the_scope_outside() {
        let code = "class ClientError: ...\nclass Factory:\n    ClientError = ClientError\n    again = ClientError\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "ClientError", 1), "m.py:ClientError@1");
        assert_eq!(r.at("m.py", "ClientError", 2), "m.py:ClientError@3");
    }

    #[test]
    fn a_use_in_a_class_body_before_a_later_definition_reads_the_builtin() {
        let code = "class C:\n    flags = set()\n    def set(self): ...\n    more = set\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "set", 1), "builtin");
        assert_eq!(r.at("m.py", "set", 2), "m.py:set@3");
    }

    #[test]
    fn a_use_at_module_level_before_the_first_binding_reads_the_builtin() {
        let code = "advance = next\nnext = 1\nlater = next\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "next", 1), "builtin");
        assert_eq!(r.at("m.py", "next", 2), "m.py:next@2");
    }

    #[test]
    fn a_function_sees_every_binding_of_its_own_names() {
        let code = "x = 1\ndef f():\n    y = x\n    x = 2\n    return y\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@4");
    }

    #[test]
    fn a_nested_function_runs_later_and_sees_every_binding() {
        let code =
            "def f():\n    return y\nclass C:\n    def m(self):\n        return z\ny = 1\nz = 2\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "y", 1), "m.py:y@6");
        assert_eq!(r.at("m.py", "z", 1), "m.py:z@7");
    }

    #[test]
    fn a_comprehension_runs_in_order() {
        let code = "vals = [late for _ in range(2)]\nlate = 1\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "late", 1), "unresolved no-binding");
    }

    #[test]
    fn a_loop_makes_a_later_binding_of_the_loop_visible_from_the_whole_loop() {
        let code = "for item in range(3):\n    print(last)\n    last = item\nprint(last)\nwhile True:\n    print(more)\n    break\nmore = 1\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "last", 1), "m.py:last@3");
        assert_eq!(r.at("m.py", "last", 2), "m.py:last@3");
        assert_eq!(r.at("m.py", "more", 1), "unresolved no-binding");
    }

    #[test]
    fn an_annotation_sees_every_binding_of_the_module() {
        let code =
            "class A:\n    def m(self, other: B) -> B: ...\nx: B = None\nclass B: ...\ny = B\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "B", 1), "m.py:B@4");
        assert_eq!(r.at("m.py", "B", 2), "m.py:B@4");
        assert_eq!(r.at("m.py", "B", 3), "m.py:B@4");
        assert_eq!(r.at("m.py", "B", 4), "m.py:B@4");
    }

    #[test]
    fn a_recursive_alias_and_a_lambda_that_names_its_variable_see_the_binding() {
        let code = "type Json = dict[str, Json] | int\nf = lambda n: f(n)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "Json", 1), "m.py:Json@1");
        assert_eq!(r.at("m.py", "f", 1), "m.py:f@2");
    }

    #[test]
    fn an_import_at_the_bottom_binds_after_the_code_above() {
        let r = run(&[
            ("a.py", "x = 1\n"),
            ("m.py", "print(x)\nfrom a import x\nprint(x)\n"),
        ]);
        assert_eq!(r.at("m.py", "x", 1), "unresolved no-binding");
        assert_eq!(r.at("m.py", "x", 3), "a.py:x@1");
    }
}

mod export_lists {
    use super::*;

    const LISTED: &str =
        "__all__ = [\"a\", \"_b\"]\n__all__ += (\"c\",)\na = 1\n_b = 2\nc = 3\nd = 4\n";

    #[test]
    fn a_star_import_brings_the_listed_names_and_only_those() {
        let r = run(&[
            ("m.py", LISTED),
            ("u.py", "from m import *\nprint(a, _b, c, d)\n"),
        ]);
        assert_eq!(r.at("u.py", "a", 1), "m.py:a@3");
        assert_eq!(r.at("u.py", "_b", 1), "m.py:_b@4");
        assert_eq!(r.at("u.py", "c", 1), "m.py:c@5");
        assert_eq!(r.at("u.py", "d", 1), "unresolved glob-import-in-file");
    }

    #[test]
    fn several_assignments_give_the_union() {
        let code = "__all__ = [\"a\"]\nif True:\n    __all__ = [\"c\"]\na = 1\nc = 3\nd = 4\n";
        let r = run(&[
            ("m.py", code),
            ("u.py", "from m import *\nprint(a, c, d)\n"),
        ]);
        assert_eq!(r.at("u.py", "a", 1), "m.py:a@4");
        assert_eq!(r.at("u.py", "c", 1), "m.py:c@5");
        assert_eq!(r.at("u.py", "d", 1), "unresolved glob-import-in-file");
    }

    #[test]
    fn a_list_that_is_not_literal_keeps_the_public_rule() {
        let code = "__all__ = names()\n_b = 2\nd = 4\n";
        let r = run(&[("m.py", code), ("u.py", "from m import *\nprint(_b, d)\n")]);
        assert_eq!(r.at("u.py", "_b", 1), "unresolved glob-import-in-file");
        assert_eq!(r.at("u.py", "d", 1), "m.py:d@3");
        let code = "__all__ = [\"a\"] + other\na = 1\nd = 4\n";
        let r = run(&[("m.py", code), ("u.py", "from m import *\nprint(a, d)\n")]);
        assert_eq!(r.at("u.py", "d", 1), "m.py:d@3");
    }

    #[test]
    fn a_list_with_a_name_that_is_not_a_string_keeps_the_public_rule() {
        let code = "__all__ = [\"a\", other]\na = 1\nd = 4\n";
        let r = run(&[("m.py", code), ("u.py", "from m import *\nprint(a, d)\n")]);
        assert_eq!(r.at("u.py", "d", 1), "m.py:d@3");
    }

    #[test]
    fn a_module_without_a_list_brings_its_public_names() {
        let r = run(&[
            ("m.py", "a = 1\n_b = 2\n"),
            ("u.py", "from m import *\nprint(a, _b)\n"),
        ]);
        assert_eq!(r.at("u.py", "a", 1), "m.py:a@1");
        assert_eq!(r.at("u.py", "_b", 1), "unresolved glob-import-in-file");
    }
}

/// The facts that an encoder needs besides the outcomes.
mod encoder_facts {
    use super::*;

    #[test]
    fn a_builtin_carries_what_it_is() {
        let r = run(&[("m.py", "print(len(str(1)), None, __name__)\n")]);
        assert_eq!(
            r.row_of("m.py", "print", 1).builtin,
            Some(DeclKind::Function)
        );
        assert_eq!(r.row_of("m.py", "len", 1).builtin, Some(DeclKind::Function));
        assert_eq!(r.row_of("m.py", "str", 1).builtin, Some(DeclKind::Class));
        assert_eq!(
            r.row_of("m.py", "__name__", 1).builtin,
            Some(DeclKind::Variable)
        );
    }

    #[test]
    fn a_builtin_that_two_lists_name_does_not_load() {
        let source = pack_source();
        let table = source
            .table
            .replacen("variable = [", "variable = [\"len\", ", 1);
        let error = Pack::load(&PackSource { table, ..source }, &grammars())
            .err()
            .expect("must fail");
        assert!(error.to_string().contains("len twice"), "{error}");
    }

    #[test]
    fn a_reference_in_the_head_of_a_class_knows_its_class_and_its_place() {
        let code = "import mod\nclass A: ...\nclass B(A, mod.C, Gen[T], metaclass=M): ...\nclass D(B):\n    x = A\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(
            r.row_of("m.py", "A", 1).base,
            Some(("B".to_owned(), 0, false))
        );
        assert_eq!(
            r.row_of("m.py", "C", 1).base,
            Some(("B".to_owned(), 1, false))
        );
        assert_eq!(
            r.row_of("m.py", "Gen", 1).base,
            Some(("B".to_owned(), 2, true))
        );
        assert_eq!(r.row_of("m.py", "T", 1).base, None);
        assert_eq!(r.row_of("m.py", "M", 1).base, None);
        assert_eq!(
            r.row_of("m.py", "B", 1).base,
            Some(("D".to_owned(), 0, false))
        );
        assert_eq!(r.row_of("m.py", "A", 2).base, None);
    }

    #[test]
    fn the_names_in_an_import_statement_have_the_import_role() {
        let code = "import a.b as c\nfrom a import f as g\nfrom . import h\nfrom a.b import *\nx = a, f, h\n";
        let r = run(&[("a/__init__.py", ""), ("a/b.py", ""), ("m.py", code)]);
        for (text, nth) in [
            ("a", 1),
            ("b", 1),
            ("a", 2),
            ("f", 1),
            ("h", 1),
            ("a", 3),
            ("b", 2),
        ] {
            assert_eq!(
                r.row_of("m.py", text, nth).role,
                Role::Import,
                "{text} {nth}"
            );
        }
        for (text, nth) in [("a", 4), ("f", 2), ("h", 2)] {
            assert_eq!(
                r.row_of("m.py", text, nth).role,
                Role::Reference,
                "{text} {nth}"
            );
        }
    }

    /// The name, the extent, the summary, and the digests of a declaration.
    type Facts = (
        String,
        (u32, u32),
        (u32, u32),
        Option<scippy_engine::BodyDigests>,
    );

    /// The declarations of a file.
    fn declarations(code: &str) -> Vec<Facts> {
        let inventory = Inventory::new(pack(), raw(&[("m.py", code)])).expect("builds");
        let linked = LinkedFacts::link(inventory.parse().expect("parses"));
        let id = inventory.id_of("m.py").expect("m");
        linked
            .declarations(id)
            .map(|d| {
                (
                    d.name.to_owned(),
                    (d.extent.start, d.extent.end),
                    (d.summary.start, d.summary.end),
                    d.digests.cloned(),
                )
            })
            .collect()
    }

    fn digests_of(code: &str, name: &str) -> scippy_engine::BodyDigests {
        declarations(code)
            .into_iter()
            .find(|d| d.0 == name)
            .and_then(|d| d.3)
            .expect("a declaration with a body")
    }

    #[test]
    fn whitespace_and_comments_change_no_digest() {
        let plain = digests_of("def f(a, b=1):\n    return a + b\n", "f");
        let spaced = digests_of(
            "def f(a,   b = 1):  # note\n    # inside\n    return a+b\n\n",
            "f",
        );
        assert_eq!(plain, spaced);
    }

    #[test]
    fn the_name_and_the_decorators_are_in_no_digest() {
        let plain = digests_of("def f(a):\n    return a\n", "f");
        assert_eq!(plain, digests_of("@d\ndef g(a):\n    return a\n", "g"));
    }

    #[test]
    fn a_change_of_the_body_changes_the_body_digest_only() {
        let a = digests_of("def f(a=1):\n    return a\n", "f");
        let b = digests_of("def f(a=1):\n    return a + 1\n", "f");
        assert_eq!(a.sig, b.sig);
        assert_ne!(a.body, b.body);
    }

    #[test]
    fn a_change_of_the_signature_changes_the_signature_digest_only() {
        let a = digests_of("def f(a=1):\n    return a\n", "f");
        let b = digests_of("def f(a=2) -> int:\n    return a\n", "f");
        assert_ne!(a.sig, b.sig);
        assert_eq!(a.body, b.body);
    }

    #[test]
    fn the_body_counts_its_named_nodes_without_comments() {
        let one = digests_of("def f():\n    # c\n    return 1\n", "f");
        assert_eq!(one.body_tokens, 3, "block, return statement, integer");
    }

    #[test]
    fn a_nested_declaration_counts_in_the_digests_of_the_one_around_it() {
        let code = "class C:\n    def m(self):\n        return 1\n";
        let outer = digests_of(code, "C");
        let inner = digests_of(code, "m");
        assert!(outer.body_tokens > inner.body_tokens);
        assert_ne!(outer.body, inner.body);
        let changed = digests_of("class C:\n    def m(self):\n        return 2\n", "C");
        assert_ne!(outer.body, changed.body);
    }

    #[test]
    fn a_variable_has_no_digests() {
        assert!(declarations("x = 1\n").iter().all(|d| d.3.is_none()));
    }

    #[test]
    fn the_summary_of_a_decorated_declaration_starts_at_its_first_decorator() {
        let code = "x = 1\n@a\n@b(1)\ndef f(): ...\n@c\nclass C: ...\nclass E: ...\n";
        let all = declarations(code);
        let of = |name: &str| all.iter().find(|d| d.0 == name).expect("declared").clone();
        let (f, c, e) = (of("f"), of("C"), of("E"));
        assert_eq!(f.2.0, code.find("@a").expect("decorator") as u32);
        assert_eq!(f.2.1, f.1.1);
        assert_eq!(c.2.0, code.find("@c").expect("decorator") as u32);
        assert_eq!(e.2, e.1);
        assert_eq!(of("x").2, of("x").1);
    }
}

/// The repair of a file with a syntax error, which its grammar gives.
mod repair {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use scippy_engine::Origin;

    use super::*;

    const BROKEN: &str = "x = 1 +\ny = 2\n";

    /// The parse of one file with a repair. The result holds what a caller asks.
    struct Parsed {
        origin: Origin,
        text: String,
        sha256: String,
        names: Vec<String>,
        losses: usize,
        calls: usize,
    }

    fn parse(files: &[(&str, &str)], repair: fn(&str) -> Option<String>) -> Vec<Parsed> {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let grammar = Grammar::new(tree_sitter_python::LANGUAGE).with_repair(move |text| {
            counter.fetch_add(1, Ordering::Relaxed);
            repair(text)
        });
        let grammars = Grammars::new().with("python", grammar);
        let pack = Pack::load(&pack_source(), &grammars).expect("the pack loads");
        let inventory = Inventory::new(Arc::new(pack), raw(files)).expect("builds");
        let parsed = inventory.parse().expect("parses");
        let linked = LinkedFacts::link(parsed);
        inventory
            .ids()
            .map(|id| {
                let file = linked.file(id);
                Parsed {
                    origin: file.origin(),
                    text: file.text().to_owned(),
                    sha256: file.sha256().to_owned(),
                    names: linked.declarations(id).map(|d| d.name.to_owned()).collect(),
                    losses: linked.losses().len(),
                    calls: calls.load(Ordering::Relaxed),
                }
            })
            .collect()
    }

    fn blank_the_plus(text: &str) -> Option<String> {
        Some(text.replace('+', " "))
    }

    #[test]
    fn a_repair_that_keeps_the_shape_and_fixes_the_tree_is_kept() {
        let parsed = parse(&[("m.py", BROKEN)], blank_the_plus);
        let one = &parsed[0];
        assert_eq!(one.origin, Origin::Repaired);
        assert_eq!(one.text, "x = 1  \ny = 2\n");
        assert_eq!(one.names, ["x", "y"]);
        assert_eq!(one.losses, 0);
        assert_eq!(
            one.sha256,
            scippy_model::sha256_hex(BROKEN.as_bytes()),
            "the hash of what the run read"
        );
    }

    #[test]
    fn a_repair_that_changes_the_length_is_not_kept() {
        let parsed = parse(&[("m.py", BROKEN)], |t: &str| Some(t.replace("+", "")));
        let one = &parsed[0];
        assert_eq!(one.origin, Origin::AsRead);
        assert_eq!(one.text, BROKEN);
        assert_eq!(one.losses, 1);
        assert_eq!(one.names, ["x"], "the facts of the text as read");
    }

    #[test]
    fn a_repair_that_moves_a_line_break_is_not_kept() {
        let parsed = parse(&[("m.py", BROKEN)], |t: &str| Some(t.replace("+\n", "\n+")));
        assert_eq!(parsed[0].origin, Origin::AsRead);
        assert_eq!(parsed[0].losses, 1);
    }

    #[test]
    fn a_repair_that_does_not_help_is_not_kept() {
        let parsed = parse(&[("m.py", BROKEN)], |t: &str| Some(t.to_owned()));
        assert_eq!(parsed[0].origin, Origin::AsRead);
        assert_eq!(parsed[0].text, BROKEN);
        assert_eq!(parsed[0].losses, 1);
    }

    #[test]
    fn a_repair_that_gives_nothing_leaves_the_file_as_read() {
        let parsed = parse(&[("m.py", BROKEN)], |_: &str| None);
        assert_eq!(parsed[0].origin, Origin::AsRead);
        assert_eq!(parsed[0].losses, 1);
    }

    #[test]
    fn a_clean_file_never_reaches_the_repair() {
        let parsed = parse(
            &[("a.py", "x = 1\n"), ("b.py", BROKEN), ("c.py", "y = 2\n")],
            blank_the_plus,
        );
        assert!(
            parsed.iter().all(|p| p.calls == 1),
            "one call for the one broken file"
        );
        assert_eq!(
            parsed.iter().map(|p| p.origin).collect::<Vec<_>>(),
            [Origin::AsRead, Origin::Repaired, Origin::AsRead]
        );
    }

    #[test]
    fn a_grammar_without_a_repair_leaves_the_file_as_read() {
        let inventory = Inventory::new(pack(), raw(&[("m.py", BROKEN)])).expect("builds");
        let parsed = inventory.parse().expect("parses");
        let id = inventory.id_of("m.py").expect("m");
        assert_eq!(parsed.get(id).origin(), Origin::AsRead);
        assert_eq!(LinkedFacts::link(parsed).losses().len(), 1);
    }
}

mod positional_only {
    use super::*;

    #[test]
    fn a_parameter_before_the_slash_takes_no_keyword() {
        let code =
            "def f(a, /, **kw):\n    pass\nf(a=1)\ndef g(a, /, b):\n    pass\ng(1, b=2)\ng(a=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "a", 1), "unresolved keyword-collected");
        assert_eq!(r.at("m.py", "b", 1), "m.py:b@4");
        assert_eq!(r.at("m.py", "a", 2), "unresolved keyword-not-a-parameter");
    }

    #[test]
    fn a_parameter_after_the_slash_takes_a_keyword() {
        let code = "def f(a=1, /, b: int = 2, *, c=3, **kw):\n    pass\nf(b=1, c=2, a=3)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "b", 1), "m.py:b@1");
        assert_eq!(r.at("m.py", "c", 1), "m.py:c@1");
        assert_eq!(r.at("m.py", "a", 1), "unresolved keyword-collected");
    }
}

/// Every place where the code binds names through a target.
mod targets {
    use super::*;

    /// The uses of the bound names, in order, resolve to the declarations on the given lines.
    fn bound(code: &str, uses: &[(&str, usize)]) {
        let r = run(&[("m.py", code)]);
        for (name, line) in uses {
            let wanted = format!("m.py:{name}@{line}");
            // The name after the line of the use: the last use of the name is the one to check.
            let nth = r
                .rows
                .iter()
                .filter(|x| x.path == "m.py" && x.text == *name)
                .count();
            assert_eq!(r.at("m.py", name, nth), wanted, "{name}");
        }
    }

    #[test]
    fn a_with_target_that_is_a_tuple_or_a_list_binds_its_names() {
        bound(
            "with f() as (host, port):\n    pass\nprint(host, port)\n",
            &[("host", 1), ("port", 1)],
        );
        bound(
            "with f() as [a, b]:\n    pass\nprint(a, b)\n",
            &[("a", 1), ("b", 1)],
        );
    }

    #[test]
    fn a_with_target_binds_nested_and_starred_names() {
        let code = "with f() as x, g() as (y, (z, *rest)):\n    pass\nprint(x, y, z, rest)\n";
        bound(code, &[("x", 1), ("y", 1), ("z", 1), ("rest", 1)]);
    }

    #[test]
    fn an_async_with_target_binds_its_names() {
        let code = "async def h():\n    async with f() as (p, q):\n        print(p, q)\n";
        bound(code, &[("p", 2), ("q", 2)]);
    }

    #[test]
    fn a_with_target_that_is_an_attribute_or_an_item_binds_no_name() {
        let code = "obj = 1\nwith f() as obj.attr:\n    pass\nwith f() as obj[0]:\n    pass\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "obj", 1), "m.py:obj@1");
        assert_eq!(r.at("m.py", "obj", 2), "m.py:obj@1");
    }

    #[test]
    fn a_for_target_binds_nested_and_starred_names() {
        bound(
            "for (a, b), *rest in xs:\n    print(a, b, rest)\n",
            &[("a", 1), ("b", 1), ("rest", 1)],
        );
        bound("for x, in xs:\n    print(x)\n", &[("x", 1)]);
        bound(
            "async def h():\n    async for (a, b), c in xs:\n        print(a, b, c)\n",
            &[("a", 2), ("b", 2), ("c", 2)],
        );
    }

    #[test]
    fn a_comprehension_target_binds_nested_names() {
        bound(
            "vals = [a + b + c for a, (b, c) in xs]\n",
            &[("a", 1), ("b", 1), ("c", 1)],
        );
        bound(
            "vals = {k: v for (k, v), *_ in xs}\n",
            &[("k", 1), ("v", 1)],
        );
    }

    #[test]
    fn an_assignment_target_binds_nested_and_starred_names() {
        bound(
            "(a, b), c = 1, 2\nprint(a, b, c)\n",
            &[("a", 1), ("b", 1), ("c", 1)],
        );
        bound(
            "[d, e] = 1\nf, *g = 1\nprint(d, e, f, g)\n",
            &[("d", 1), ("e", 1), ("f", 2), ("g", 2)],
        );
    }
}

/// The patterns of a match statement: a name binds, a dotted name reads, a keyword names a field.
mod patterns {
    use super::*;

    const MOD: &str = "class Const:\n    Inner = 1\nclass Cls: ...\n";
    const MATCH: &str = "import mod\nclass Point:\n    x = 0\n    y = 0\nmatch p:\n    case mod.Const.Inner:\n        pass\n    case Point(x=0, y=yy):\n        print(yy)\n    case mod.Cls():\n        pass\n    case {\"k\": v, **rest}:\n        print(v, rest)\n    case [a, b, *others]:\n        print(a, b, others)\n    case Point() | mod.Cls():\n        pass\n    case (c, d) as both:\n        print(c, d, both)\n    case int(n):\n        print(n)\n    case _:\n        pass\n";

    fn report() -> Report {
        run(&[("mod.py", MOD), ("m.py", MATCH)])
    }

    #[test]
    fn a_dotted_value_pattern_reads_each_name_through_the_one_before() {
        let r = report();
        assert_eq!(r.at("m.py", "mod", 1), "module mod.py");
        assert_eq!(r.at("m.py", "Const", 1), "mod.py:Const@1");
        assert_eq!(r.at("m.py", "Inner", 1), "mod.py:Inner@2");
    }

    #[test]
    fn a_class_pattern_reads_its_class_and_its_keywords_name_fields() {
        let r = report();
        assert_eq!(r.at("m.py", "Point", 1), "m.py:Point@2");
        assert_eq!(r.at("m.py", "x", 1), "m.py:x@3");
        assert_eq!(r.at("m.py", "y", 1), "m.py:y@4");
        assert_eq!(r.at("m.py", "Cls", 1), "mod.py:Cls@3");
        assert_eq!(r.at("m.py", "Cls", 2), "mod.py:Cls@3");
    }

    #[test]
    fn a_capture_name_binds_in_every_form_of_a_pattern() {
        let r = report();
        for (name, line) in [
            ("yy", 8),
            ("v", 12),
            ("rest", 12),
            ("a", 14),
            ("b", 14),
            ("others", 14),
            ("c", 18),
            ("d", 18),
            ("both", 18),
            ("n", 20),
        ] {
            assert_eq!(
                r.at("m.py", name, 1),
                format!("m.py:{name}@{line}"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_capture_name_in_an_or_pattern_and_the_wildcard_leave_no_reference_without_a_binding() {
        let r = report();
        assert!(
            r.rows
                .iter()
                .filter(|x| x.path == "m.py")
                .all(|x| !x.answer.contains("no-binding") || x.text == "p")
        );
    }

    #[test]
    fn a_keyword_of_a_class_pattern_names_a_member_that_the_class_declares_in_a_method() {
        let code = "class P:\n    def __init__(self):\n        self.size = 1\nmatch q:\n    case P(size=s):\n        print(s)\n    case P(nothing=t):\n        pass\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "size", 1), "m.py:size@3");
        assert_eq!(r.at("m.py", "nothing", 1), "unresolved member-not-found");
    }
}

/// The names in a quoted annotation are references with their own spans.
mod quoted_annotations {
    use super::*;

    const CODE: &str = "import mod\nclass C: ...\nclass D:\n    def m(self, x: \"C | D\", y: list[\"C\"], z: \"mod.E\" = None, w: Optional[\"C\"] = None, k: t.List[\"C\"] = 1) -> \"C\":\n        v: \"C\" = None\n        u: \"C\" | \"D\" | None = None\n        lit: Literal[\"abc\"] = \"abc\"\n        w2 = \"C\"\n        return \"E\\n\"\n";

    fn report() -> Report {
        run(&[("mod.py", "class E: ...\n"), ("m.py", CODE)])
    }

    fn count(r: &Report, text: &str) -> usize {
        r.rows
            .iter()
            .filter(|x| x.path == "m.py" && x.text == text)
            .count()
    }

    #[test]
    fn each_name_in_a_quoted_annotation_is_a_reference_that_resolves() {
        let r = report();
        assert_eq!(count(&r, "C"), 7, "x, y, w, k, the return type, v, u");
        for nth in 1..=7 {
            assert_eq!(r.at("m.py", "C", nth), "m.py:C@2", "C {nth}");
        }
        assert_eq!(r.at("m.py", "D", 1), "m.py:D@3");
        assert_eq!(r.at("m.py", "D", 2), "m.py:D@3");
        assert_eq!(r.at("m.py", "mod", 2), "module mod.py");
        assert_eq!(r.at("m.py", "E", 1), "mod.py:E@1");
    }

    #[test]
    fn a_string_that_is_no_annotation_or_holds_an_escape_or_a_literal_gives_no_reference() {
        let r = report();
        assert_eq!(count(&r, "abc"), 0, "a literal value");
        assert_eq!(
            count(&r, "E"),
            1,
            "only the one of mod.E; the string with an escape gives none"
        );
    }

    #[test]
    fn a_quoted_annotation_that_does_not_parse_gives_no_reference() {
        let code = "class C: ...\ndef f(a: \"C |\", b: \"not valid code\", c: \"\") -> None: ...\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(count(&r, "C"), 0);
        assert_eq!(count(&r, "valid"), 0);
    }

    #[test]
    fn a_multi_line_quoted_annotation_gives_references_at_their_own_lines() {
        let code =
            "class C: ...\nclass D: ...\ndef f(a: \"\"\"(\n    C\n    | D\n)\"\"\") -> None: ...\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "C", 1), "m.py:C@1");
        assert_eq!(r.at("m.py", "D", 1), "m.py:D@2");
    }
}

/// A folder of modules with no file of its own is a namespace package.
mod namespace {
    use super::*;

    fn files() -> Vec<(&'static str, &'static str)> {
        vec![
            ("ns/sub/mod.py", "def f():\n    pass\n"),
            ("ns/sub/other.py", "x = 1\n"),
            (
                "ns/sub/near.py",
                "from . import mod\nfrom .other import x\n",
            ),
            (
                "use.py",
                "from ns.sub import mod\nimport ns.sub.other\nfrom ns import sub\nfrom ns import missing\nmod.f()\n",
            ),
        ]
    }

    #[test]
    fn a_module_below_a_folder_with_no_init_file_is_found() {
        let r = run(&files());
        assert_eq!(r.at("use.py", "mod", 1), "module ns/sub/mod.py");
        assert_eq!(r.at("use.py", "f", 1), "ns/sub/mod.py:f@1");
        assert_eq!(r.at("use.py", "other", 1), "module ns/sub/other.py");
    }

    #[test]
    fn a_segment_that_names_only_a_folder_has_an_honest_answer_and_no_target() {
        let r = run(&files());
        assert_eq!(r.at("use.py", "ns", 1), "unresolved namespace-folder");
        assert_eq!(r.at("use.py", "sub", 1), "unresolved namespace-folder");
        assert_eq!(r.at("use.py", "ns", 2), "unresolved namespace-folder");
        assert_eq!(r.at("use.py", "sub", 2), "unresolved namespace-folder");
        assert_eq!(r.at("use.py", "ns", 3), "unresolved namespace-folder");
        assert_eq!(r.at("use.py", "sub", 3), "unresolved namespace-folder");
    }

    #[test]
    fn a_name_that_the_folder_lacks_is_not_in_the_module() {
        let r = run(&files());
        assert_eq!(
            r.at("use.py", "missing", 1),
            "unresolved name-not-in-module"
        );
    }

    #[test]
    fn a_relative_import_in_a_namespace_folder_finds_its_neighbors() {
        let r = run(&files());
        assert_eq!(r.at("ns/sub/near.py", "mod", 1), "module ns/sub/mod.py");
        assert_eq!(r.at("ns/sub/near.py", "x", 1), "ns/sub/other.py:x@1");
    }

    #[test]
    fn a_regular_package_wins_over_a_folder_of_the_same_name() {
        let r = run(&[
            ("a/other.py", "y = 1\n"),
            ("src/a/__init__.py", "thing = 1\n"),
            ("use.py", "from a import thing\n"),
        ]);
        assert_eq!(r.at("use.py", "thing", 1), "src/a/__init__.py:thing@1");
    }

    #[test]
    fn a_relative_import_at_the_top_has_no_folder_to_climb_to() {
        let r = run(&[
            ("helper.py", "z = 1\n"),
            ("top.py", "from . import helper\n"),
        ]);
        assert_eq!(r.at("top.py", "helper", 1), "unresolved module-not-found");
    }
}

mod receiver_vetoes {
    use super::*;

    #[test]
    fn a_static_method_with_other_decorators_has_no_receiver() {
        let code = "class A:\n    @other\n    @staticmethod\n    def s(self):\n        self.w = 1\n    @staticmethod\n    @other\n    def t(self: int):\n        self.v = 1\n    def m(self):\n        return self.w, self.v\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "w", 2), "unresolved member-not-found");
        assert_eq!(r.at("m.py", "v", 2), "unresolved member-not-found");
    }

    #[test]
    fn a_method_with_other_decorators_keeps_its_receiver() {
        let code = "class A:\n    @one\n    @two\n    def s(self):\n        self.w = 1\n    def m(self):\n        return self.w\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "w", 1), "m.py:w@5");
    }
}

/// The names of the builtins stub.
mod builtin_names {
    use super::*;

    #[test]
    fn every_name_of_the_stub_is_a_builtin_with_its_kind() {
        let r = run(&[(
            "m.py",
            "print(help, sentinel, WindowsError, function, frozendict, UnicodeWarning, __lazy_import__, ImportCycleError, PythonFinalizationError)\n",
        )]);
        let kind = |name: &str| r.row_of("m.py", name, 1).builtin;
        assert_eq!(kind("help"), Some(DeclKind::Variable));
        assert_eq!(kind("WindowsError"), Some(DeclKind::Variable));
        assert_eq!(kind("__lazy_import__"), Some(DeclKind::Function));
        for name in [
            "sentinel",
            "function",
            "frozendict",
            "UnicodeWarning",
            "ImportCycleError",
            "PythonFinalizationError",
        ] {
            assert_eq!(kind(name), Some(DeclKind::Class), "{name}");
        }
    }
}

/// A name that the code imports from outside the project: the code itself names the target.
mod outside {
    use super::*;

    #[test]
    fn a_name_that_a_from_import_takes_is_outside_in_the_statement_and_at_each_use() {
        let r = run(&[("m.py", "from yaml import load\nload(1)\n")]);
        assert_eq!(r.at("m.py", "yaml", 1), "outside unlisted yaml");
        assert_eq!(r.at("m.py", "load", 1), "outside unlisted yaml:load");
        assert_eq!(r.at("m.py", "load", 2), "outside unlisted yaml:load");
        assert_eq!(r.route("m.py", "load", 2), "import");
    }

    #[test]
    fn a_module_that_the_pack_lists_is_outside_and_listed() {
        let r = run(&[(
            "m.py",
            "from typing import Optional\nimport json\nOptional\njson.dumps(1)\n",
        )]);
        assert_eq!(r.at("m.py", "typing", 1), "outside listed typing");
        assert_eq!(
            r.at("m.py", "Optional", 1),
            "outside listed typing:Optional"
        );
        assert_eq!(
            r.at("m.py", "Optional", 2),
            "outside listed typing:Optional"
        );
        assert_eq!(r.at("m.py", "json", 1), "outside listed json");
        assert_eq!(r.at("m.py", "json", 2), "outside listed json");
        assert_eq!(r.at("m.py", "dumps", 1), "outside listed json:dumps");
    }

    #[test]
    fn a_plain_import_and_its_first_member_are_outside() {
        let r = run(&[("m.py", "import yaml\nyaml.safe_load(1)\n")]);
        assert_eq!(r.at("m.py", "yaml", 1), "outside unlisted yaml");
        assert_eq!(r.at("m.py", "yaml", 2), "outside unlisted yaml");
        assert_eq!(
            r.at("m.py", "safe_load", 1),
            "outside unlisted yaml:safe_load"
        );
    }

    #[test]
    fn an_alias_names_the_module_and_the_first_member_the_name() {
        let r = run(&[(
            "m.py",
            "import numpy as np\nnp.array(1)\nnp.linalg.norm(2)\n",
        )]);
        assert_eq!(r.at("m.py", "np", 2), "outside unlisted numpy");
        assert_eq!(r.at("m.py", "array", 1), "outside unlisted numpy:array");
        assert_eq!(r.at("m.py", "linalg", 1), "outside unlisted numpy:linalg");
    }

    #[test]
    fn a_member_past_the_first_stays_unresolved() {
        let r = run(&[(
            "m.py",
            "import numpy as np\nnp.linalg.norm(2)\nfrom os import path\npath.join(1)\n",
        )]);
        assert_eq!(r.at("m.py", "norm", 1), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "join", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn a_dotted_import_names_each_segment_and_the_code_that_imports_a_path_reads_through_it() {
        let r = run(&[(
            "m.py",
            "import os.path\nimport a.b.c\nos.path.join(1)\na.b.c.f\n",
        )]);
        assert_eq!(r.at("m.py", "os", 1), "outside listed os");
        assert_eq!(r.at("m.py", "path", 1), "outside listed os.path");
        assert_eq!(r.at("m.py", "a", 1), "outside unlisted a");
        assert_eq!(r.at("m.py", "b", 1), "outside unlisted a.b");
        assert_eq!(r.at("m.py", "c", 1), "outside unlisted a.b.c");
        assert_eq!(r.at("m.py", "path", 2), "outside listed os.path");
        assert_eq!(r.at("m.py", "join", 1), "outside listed os.path:join");
        assert_eq!(r.at("m.py", "b", 2), "outside unlisted a.b");
        assert_eq!(r.at("m.py", "c", 2), "outside unlisted a.b.c");
        assert_eq!(r.at("m.py", "f", 1), "outside unlisted a.b.c:f");
    }

    #[test]
    fn a_name_with_an_outside_import_and_a_project_fallback_keeps_the_old_answer() {
        let code = "try:\n    from yaml import load\nexcept ImportError:\n    def load(s):\n        return s\nload(1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "load", 2), "unresolved partly-outside");
    }

    #[test]
    fn two_different_outside_imports_of_one_name_stay_unresolved() {
        let code =
            "try:\n    import ujson as json\nexcept ImportError:\n    import json\njson.dumps(1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "json", 3), "unresolved module-not-found");
        assert_eq!(r.at("m.py", "dumps", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn two_equal_outside_imports_of_one_name_are_one_outside_name() {
        let r = run(&[("m.py", "import yaml\nimport yaml\nyaml\n")]);
        assert_eq!(r.at("m.py", "yaml", 3), "outside unlisted yaml");
    }

    #[test]
    fn a_name_that_the_project_holds_as_a_folder_or_a_file_is_not_outside() {
        let r = run(&[
            ("deep/data/x.py", "v = 1\n"),
            ("deep/tool.py", "w = 1\n"),
            ("m.py", "import data\nimport tool\nfrom data import q\n"),
        ]);
        assert_eq!(r.at("m.py", "data", 1), "unresolved module-not-found");
        assert_eq!(r.at("m.py", "tool", 1), "unresolved module-not-found");
        assert_eq!(r.at("m.py", "q", 1), "unresolved module-not-found");
    }

    #[test]
    fn a_relative_import_is_never_outside() {
        let r = run(&[
            ("pkg/__init__.py", ""),
            ("pkg/a.py", "from .nothing import x\nfrom . import y\n"),
        ]);
        assert_eq!(r.at("pkg/a.py", "x", 1), "unresolved module-not-found");
        assert_eq!(r.at("pkg/a.py", "y", 1), "unresolved name-not-in-module");
    }

    #[test]
    fn a_star_import_from_outside_names_nothing() {
        let r = run(&[("m.py", "from yaml import *\nload(1)\n")]);
        assert_eq!(r.at("m.py", "load", 1), "unresolved glob-import-in-file");
    }

    #[test]
    fn a_base_class_from_outside_is_outside_and_a_base() {
        let code = "from ext import Base\nclass A(Base): ...\ndef f(a: A):\n    a.m()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "Base", 1), "outside unlisted ext:Base");
        assert_eq!(r.at("m.py", "Base", 2), "outside unlisted ext:Base");
        assert_eq!(
            r.row_of("m.py", "Base", 2).base,
            Some(("A".to_owned(), 0, false))
        );
        assert_eq!(
            r.at("m.py", "m", 1),
            "unresolved member-may-be-in-external-base"
        );
    }

    #[test]
    fn an_outside_module_in_a_union_reads_no_member() {
        let code = "import ext\nclass A:\n    def m(self): ...\nif c:\n    o = ext\nelse:\n    o = A()\no.m()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn an_outside_name_in_an_annotation_is_still_an_outside_type() {
        let code = "from typing import Optional\nclass A:\n    def m(self): ...\ndef f(x: Optional[A]):\n    x.m()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@3");
    }
}

/// The engine holds no language name and no language rule: a search of its source finds none.
/// A type that the code writes on the first parameter of a method wins over the receiver role.
mod written_receivers {
    use super::*;

    const META: &str = "from typing import TypeVar\nclass Base:\n    _instances = {}\n    def make(self): ...\n_T = TypeVar(\"_T\", bound=\"Base\")\nclass Meta(type):\n    _instances = {}\n    def __call__(cls: type[_T], key):\n        return cls._instances\n";

    #[test]
    fn a_class_parameter_with_a_bounded_type_variable_reads_the_bound() {
        let r = run(&[("m.py", META)]);
        assert_eq!(r.at("m.py", "_instances", 1), "m.py:_instances@3");
    }

    #[test]
    fn the_bound_is_read_as_a_name_a_quoted_name_or_a_dotted_name() {
        let code = "import typing\nclass Base:\n    n = 1\nA = typing.TypeVar('A', bound=Base)\nB = typing.TypeVar('B', bound='Base')\nclass Meta(type):\n    def f(cls: type[A]):\n        return cls.n\n    def g(cls: type[B]):\n        return cls.n\n    def h(self: A):\n        return self.n\n";
        let r = run(&[("m.py", code)]);
        for nth in 1..=3 {
            assert_eq!(r.at("m.py", "n", nth), "m.py:n@3", "{nth}");
        }
    }

    #[test]
    fn a_type_variable_with_no_bound_leaves_the_receiver_role() {
        let code = "from typing import TypeVar\nT = TypeVar('T')\nclass Meta(type):\n    n = 1\n    def f(self: T):\n        return self.n\n    def g(cls: type[T]):\n        return cls.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@4");
        assert_eq!(r.at("m.py", "n", 2), "m.py:n@4");
    }

    #[test]
    fn a_type_variable_with_constraints_is_a_union() {
        let code = "from typing import TypeVar\nclass A:\n    def m(self): ...\nclass B:\n    def m(self): ...\nT = TypeVar('T', A, B)\nclass Meta(type):\n    def f(cls: type[T]):\n        return cls.m\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "ambiguous [m.py:m@3 | m.py:m@5]");
    }

    #[test]
    fn a_plain_class_self_and_a_class_of_a_class_method_win_over_the_role() {
        let code = "class Base:\n    n = 1\nclass Mixin:\n    def f(self: Base):\n        return self.n\n    @classmethod\n    def g(cls: type[Base]):\n        return cls.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@2");
        assert_eq!(r.at("m.py", "n", 2), "m.py:n@2");
    }

    #[test]
    fn the_name_of_the_own_type_reads_the_class_around_the_method() {
        let code = "from typing import Self\nclass A:\n    n = 1\n    def f(self: Self):\n        return self.n\n    @classmethod\n    def g(cls: type[Self]):\n        return cls.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@3");
        assert_eq!(r.at("m.py", "n", 2), "m.py:n@3");
    }

    #[test]
    fn a_bounded_type_parameter_of_the_function_reads_the_bound() {
        let code = "class Base:\n    n = 1\nclass Meta(type):\n    n = 2\n    def f[T: Base](cls: type[T]):\n        return cls.n\n    def g[T: 'Base'](self: T):\n        return self.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@2");
        assert_eq!(r.at("m.py", "n", 2), "m.py:n@2");
    }

    #[test]
    fn a_type_variable_of_the_receiver_stands_for_the_class_of_the_receiver_in_the_head() {
        let code = "from typing import TypeVar\nT = TypeVar('T', bound='Client')\nclass Client:\n    def __enter__(self: T) -> T: ...\n    def own(self): ...\nclass Sub(Client):\n    def only_sub(self): ...\ndef f():\n    with Sub() as c:\n        c.only_sub()\n        c.own()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "only_sub", 1), "m.py:only_sub@7");
        assert_eq!(r.at("m.py", "own", 1), "m.py:own@5");
    }

    #[test]
    fn a_type_variable_in_a_result_or_a_field_is_fixed_later_and_says_nothing() {
        let code = "from typing import TypeVar\nT = TypeVar('T', bound='Base')\nclass Base:\n    def m(self): ...\nclass Sub(Base):\n    def only_sub(self): ...\nclass Box:\n    value: T\ndef ok(x: T) -> T:\n    x.m()\n    return x\ndef f(s: Sub, b: Box):\n    ok(s).only_sub()\n    b.value.only_sub()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@4");
        assert_eq!(r.at("m.py", "only_sub", 1), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "only_sub", 2), "unresolved receiver-unknown");
    }

    #[test]
    fn a_type_parameter_with_no_bound_leaves_the_receiver_role() {
        let code =
            "class Meta(type):\n    n = 2\n    def f[T](cls: type[T]):\n        return cls.n\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "n", 1), "m.py:n@2");
    }
}

/// A test that stops the program shows the type of a name for the rest of the block.
mod narrowing_after_assert {
    use super::*;

    const CLASSES: &str = "class Base:\n    def m(self): ...\nclass Sub(Base):\n    def only_sub(self): ...\n    def m(self): ...\ndef get() -> Base: ...\n";

    #[test]
    fn an_assert_narrows_the_name_for_the_rest_of_the_scope_also_in_a_loop() {
        let code = format!(
            "{CLASSES}def f():\n    x = get()\n    assert isinstance(x, Sub)\n    for i in range(3):\n        if i:\n            x.only_sub()\n    x.m()\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only_sub", 1), "m.py:only_sub@4");
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@5");
    }

    #[test]
    fn the_class_of_the_assert_can_be_a_dotted_name_or_a_tuple() {
        let lib = "class B:\n    def only_b(self): ...\nclass C:\n    def only_b(self): ...\n";
        let code = "import lib\nclass Base: ...\ndef get() -> Base: ...\ndef f():\n    x = get()\n    assert isinstance(x, lib.B)\n    x.only_b()\ndef g():\n    y = get()\n    assert isinstance(y, (lib.B, lib.C))\n    y.only_b()\n";
        let r = run(&[("lib.py", lib), ("m.py", code)]);
        assert_eq!(r.at("m.py", "only_b", 1), "lib.py:only_b@2");
        assert_eq!(
            r.at("m.py", "only_b", 2),
            "ambiguous [lib.py:only_b@2 | lib.py:only_b@4]"
        );
    }

    #[test]
    fn the_name_binds_again_and_the_test_no_longer_holds() {
        let code = format!(
            "{CLASSES}def f():\n    x = get()\n    assert isinstance(x, Sub)\n    x.only_sub()\n    x = get()\n    x.only_sub()\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only_sub", 1), "m.py:only_sub@4");
        assert_eq!(r.at("m.py", "only_sub", 2), "unresolved member-not-found");
    }

    #[test]
    fn a_loop_that_binds_the_name_again_ends_the_test_for_all_of_the_loop() {
        let code = format!(
            "{CLASSES}def f():\n    x = get()\n    assert isinstance(x, Sub)\n    for i in range(3):\n        x.only_sub()\n        x = get()\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only_sub", 1), "unresolved member-not-found");
    }

    #[test]
    fn an_assert_in_a_nested_block_holds_to_the_end_of_that_block() {
        let code = format!(
            "{CLASSES}def f(c):\n    x = get()\n    if c:\n        assert isinstance(x, Sub)\n        x.only_sub()\n    x.only_sub()\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only_sub", 1), "m.py:only_sub@4");
        assert_eq!(r.at("m.py", "only_sub", 2), "unresolved member-not-found");
    }

    #[test]
    fn a_test_of_a_base_class_does_not_make_the_declared_subclass_more_general() {
        let code = "class Base:\n    def m(self): ...\nclass Sub(Base):\n    def m(self): ...\ndef get() -> Sub: ...\ndef f():\n    x = get()\n    assert isinstance(x, Base)\n    x.m()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@4");
    }

    #[test]
    fn a_test_of_a_subclass_makes_the_declared_class_more_specific() {
        let code = "class Base:\n    def m(self): ...\nclass Sub(Base):\n    def m(self): ...\ndef get() -> Base: ...\ndef f():\n    x = get()\n    assert isinstance(x, Sub)\n    x.m()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "m", 1), "m.py:m@4");
    }

    #[test]
    fn an_assert_in_a_module_narrows_the_rest_of_the_module() {
        let code = format!("{CLASSES}x = get()\nassert isinstance(x, Sub)\nx.only_sub()\n");
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only_sub", 1), "m.py:only_sub@4");
    }
}

/// The keyword of a call of a union of classes names a parameter only when every member is known.
mod keyword_of_a_union {
    use super::*;

    #[test]
    fn a_union_of_known_classes_gives_the_parameter_of_each_constructor() {
        let code = "class A:\n    def __init__(self, path, lifetime): ...\nclass B:\n    def __init__(self, path, lifetime): ...\ndef f(kind: type[A | B]):\n    kind('p', lifetime=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(
            r.at("m.py", "lifetime", 1),
            "ambiguous [m.py:lifetime@2 | m.py:lifetime@4]"
        );
    }

    #[test]
    fn a_member_of_the_union_that_lacks_the_callee_adds_nothing() {
        let code = "class A:\n    def run(self, lifetime): ...\nclass B:\n    pass\ndef f(x: A | B):\n    x.run(lifetime=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "lifetime", 1), "m.py:lifetime@2");
    }

    #[test]
    fn a_member_that_the_engine_does_not_know_makes_the_answer_unresolved() {
        let code = "from lib import C\nclass A:\n    def __init__(self, path, lifetime): ...\nclass B:\n    def __init__(self, path, lifetime): ...\ndef f(kind: type[A | B | C]):\n    kind('p', lifetime=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "lifetime", 1), "unresolved callee-unknown");
    }

    #[test]
    fn a_member_whose_name_does_not_resolve_makes_the_answer_unresolved() {
        let code = "class A:\n    def __init__(self, path, lifetime): ...\ndef f(kind: type[A | Missing]):\n    kind('p', lifetime=1)\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "lifetime", 1), "unresolved callee-unknown");
    }
}

/// The type of a name that depends on itself: a cycle adds nothing, and it is no unknown part.
mod type_cycles {
    use super::*;

    const RETRY: &str = "from typing import Self\nclass Retry:\n    def __init__(self, total=0): ...\n    def increment(self, method=None) -> Self: ...\n    def only(self): ...\n";

    #[test]
    fn a_name_that_a_call_of_its_own_type_binds_again_keeps_its_type() {
        let code = format!(
            "{RETRY}def f():\n    retry = Retry(total=3)\n    retry = retry.increment(method=\"GET\")\n    retry.only()\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "increment", 1), "m.py:increment@4");
        assert_eq!(r.at("m.py", "method", 1), "m.py:method@4");
        assert_eq!(r.at("m.py", "only", 1), "m.py:only@5");
        assert_eq!(r.at("m.py", "total", 1), "m.py:total@3");
    }

    #[test]
    fn a_real_unknown_part_stays_unknown_beside_a_cycle() {
        let code = format!(
            "{RETRY}def f(other):\n    x = Retry()\n    x = x.increment()\n    x = other(x)\n    x.only()\n    x.increment(method=1)\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only", 1), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "method", 1), "unresolved callee-unknown");
    }

    #[test]
    fn a_name_with_no_source_outside_the_cycle_has_no_type() {
        let code = format!("{RETRY}def f():\n    x = x.increment()\n    x.only()\n");
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn two_names_that_bind_each_other_have_the_type_of_the_real_source() {
        let code = format!(
            "{RETRY}def f():\n    a = b.increment()\n    b = a.increment()\n    b = Retry()\n    a.only()\n    b.only()\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only", 1), "m.py:only@5");
        assert_eq!(r.at("m.py", "only", 2), "m.py:only@5");
        let again = format!(
            "{RETRY}def f():\n    b = a.increment()\n    a = b.increment()\n    a = Retry()\n    a.only()\n    b.only()\n"
        );
        let r = run(&[("m.py", &again)]);
        assert_eq!(r.at("m.py", "only", 1), "m.py:only@5");
        assert_eq!(r.at("m.py", "only", 2), "m.py:only@5");
    }

    #[test]
    fn a_long_cycle_ends_in_a_type_and_not_in_the_depth_limit() {
        let code = format!(
            "{RETRY}def f():\n    a = b.increment()\n    b = c.increment()\n    c = d.increment()\n    d = e.increment()\n    e = g.increment()\n    g = a.increment()\n    g = Retry()\n    a.only()\n    e.only()\n"
        );
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only", 1), "m.py:only@5");
        assert_eq!(r.at("m.py", "only", 2), "m.py:only@5");
    }

    #[test]
    fn many_bindings_of_one_name_make_one_step_of_depth() {
        let mut code = format!("{RETRY}def f():\n    retry = Retry(total=0)\n");
        for _ in 0..40 {
            code.push_str("    retry = retry.increment(method=\"GET\")\n");
        }
        code.push_str("    retry.only()\n");
        let r = run(&[("m.py", &code)]);
        assert_eq!(r.at("m.py", "only", 1), "m.py:only@5");
        assert_eq!(r.at("m.py", "increment", 40), "m.py:increment@4");
        assert_eq!(r.at("m.py", "method", 40), "m.py:method@4");
    }

    #[test]
    fn a_loop_that_follows_a_link_of_its_own_type_keeps_the_type() {
        let code = "class Node:\n    next: Node | None\n    value: int\ndef f(start: Node):\n    node = start\n    while node:\n        node = node.next\n        node.value\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "next", 1), "m.py:next@2");
        assert_eq!(r.at("m.py", "value", 1), "m.py:value@3");
    }

    #[test]
    fn the_answers_do_not_depend_on_the_order_of_the_files_or_of_the_functions() {
        let one = format!(
            "{RETRY}def g():\n    p = q.increment()\n    q = p.increment()\n    q = Retry()\n    p.only()\n    q.only()\ndef f():\n    x = Retry()\n    x = x.increment()\n    x.only()\n"
        );
        let two = "from m import Retry\ndef h():\n    u = v.increment()\n    v = u.increment()\n    u = Retry()\n    v.only()\n    u.only()\n";
        let forward = run(&[("m.py", &one), ("n.py", two)]);
        let reverse = run(&[("n.py", two), ("m.py", &one)]);
        let key = |r: &Report| {
            let mut all: Vec<_> = r
                .rows
                .iter()
                .map(|row| (row.path.clone(), row.text.clone(), row.answer.clone()))
                .collect();
            all.sort();
            all
        };
        assert_eq!(key(&forward), key(&reverse));
        assert_eq!(forward.at("n.py", "only", 1), "m.py:only@5");
        let swapped = format!(
            "{RETRY}def f():\n    x = Retry()\n    x = x.increment()\n    x.only()\ndef g():\n    p = q.increment()\n    q = p.increment()\n    q = Retry()\n    p.only()\n    q.only()\n"
        );
        let third = run(&[("m.py", &swapped), ("n.py", two)]);
        assert_eq!(third.at("m.py", "only", 1), "m.py:only@5");
        assert_eq!(third.at("m.py", "only", 2), "m.py:only@5");
        assert_eq!(third.at("m.py", "only", 3), "m.py:only@5");
    }

    #[test]
    fn a_loop_over_an_iterator_that_gives_itself_ends_with_an_unknown_element() {
        let named =
            "class S:\n    def __iter__(self) -> \"S\": ...\nfor item in S():\n    item.value\n";
        let own = "from typing import Self\nclass S:\n    def __iter__(self) -> Self: ...\nfor item in S():\n    item.value\nfor other in S():\n    other.value\n";
        let awaited = "from typing import Self\nclass S:\n    def __aiter__(self) -> Self: ...\nasync def f():\n    async for item in S():\n        item.value\n";
        let each_other = "class A:\n    def __iter__(self) -> \"B\": ...\nclass B:\n    def __iter__(self) -> A: ...\nfor item in A():\n    item.value\n";
        for code in [named, own, awaited, each_other] {
            let r = run(&[("m.py", code)]);
            assert_eq!(
                r.at("m.py", "value", 1),
                "unresolved receiver-unknown",
                "{code}"
            );
        }
        let r = run(&[("m.py", own)]);
        assert_eq!(r.at("m.py", "value", 2), "unresolved receiver-unknown");
    }

    #[test]
    fn the_unknown_element_of_an_iterator_stays_beside_another_binding() {
        const CLASSES: &str =
            "class B:\n    value: int\nclass S:\n    def __iter__(self) -> \"S\": ...\n";
        for body in [
            "def f():\n    for x in S():\n        pass\n    x = B()\n    x.value\n",
            "def f():\n    x = B()\n    for x in S():\n        pass\n    x.value\n",
        ] {
            let code = format!("{CLASSES}{body}");
            let r = run(&[("m.py", &code)]);
            assert_eq!(
                r.at("m.py", "value", 1),
                "unresolved receiver-unknown",
                "{code}"
            );
        }
    }

    #[test]
    fn a_call_that_wraps_its_own_type_again_keeps_its_class() {
        // Each round of the cycle gives a type that holds the one before. The bound on the levels
        // of arguments ends it: the class is known, and only a deep argument is not.
        let code = "class A:\n    def wrap(self) -> \"A[Self]\": ...\ndef f():\n    x = A()\n    while x:\n        x = x.wrap()\n    x.wrap()\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "wrap", 1), "m.py:wrap@2");
        assert_eq!(r.at("m.py", "wrap", 2), "m.py:wrap@2");
    }

    /// `count` classes, each of which gives the next one to a loop. The last one gives a list of
    /// `C`.
    fn iterator_chain(count: usize) -> String {
        let mut code = String::from("class C:\n    value: int\n");
        for i in 0..count {
            let next = if i + 1 == count {
                "list[C]".to_owned()
            } else {
                format!("I{}", i + 1)
            };
            code.push_str(&format!(
                "class I{i}:\n    def __iter__(self) -> \"{next}\": ...\n"
            ));
        }
        code.push_str("for item in I0():\n    item.value\n");
        code
    }

    #[test]
    fn a_chain_of_iterators_gives_its_element_up_to_the_limit() {
        let r = run(&[("m.py", &iterator_chain(32))]);
        assert_eq!(r.at("m.py", "value", 1), "m.py:value@2");
        let r = run(&[("m.py", &iterator_chain(33))]);
        assert_eq!(r.at("m.py", "value", 1), "unresolved too-deep");
    }

    #[test]
    fn an_iterator_that_gives_a_new_instance_each_time_stops_at_the_limit() {
        let code = "from typing import Self\nclass A:\n    def __iter__(self) -> \"A[list[Self]]\": ...\nfor item in A():\n    item.value\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "value", 1), "unresolved too-deep");
    }

    #[test]
    fn the_elements_of_iterators_do_not_depend_on_the_order_of_questions_or_files() {
        let classes = "from typing import Self\nclass C:\n    value: int\nclass S:\n    def __iter__(self) -> Self: ...\nclass A:\n    def __iter__(self) -> \"B | list[C]\": ...\nclass B:\n    def __iter__(self) -> A: ...\n";
        let uses = "from m import A, B, C, S\ndef f():\n    for x in S():\n        x.value\n    x = C()\n    x.value\ndef g():\n    for p in A():\n        p.value\n    for q in B():\n        q.value\n";
        let answers = |r: &Report| {
            let mut all: Vec<_> = r
                .rows
                .iter()
                .map(|row| (row.path.clone(), row.text.clone(), row.answer.clone()))
                .collect();
            all.sort();
            all
        };
        let forward = run(&[("m.py", classes), ("n.py", uses)]);
        let backward = run_in_order(&[("n.py", uses), ("m.py", classes)], true);
        assert_eq!(answers(&forward), answers(&backward));
        for nth in 1..=4 {
            assert_eq!(
                forward.at("n.py", "value", nth),
                "unresolved receiver-unknown"
            );
        }
    }
}

mod kernel_order {
    use super::*;

    /// (path, reference text, nth occurrence, answer, route) sorted, so equal source meaning
    /// compares equal without depending on byte offsets.
    fn key(r: &Report) -> Vec<(String, String, usize, String, String)> {
        let mut seen: std::collections::HashMap<(String, String), usize> =
            std::collections::HashMap::new();
        let mut out = Vec::new();
        for row in &r.rows {
            let n = seen
                .entry((row.path.clone(), row.text.clone()))
                .or_default();
            *n += 1;
            out.push((
                row.path.clone(),
                row.text.clone(),
                *n,
                row.answer.clone(),
                row.route.clone(),
            ));
        }
        out.sort();
        out
    }

    #[test]
    fn every_file_and_reference_visitation_order_gives_the_same_answers() {
        let files = [
            (
                "a.py",
                "from b import x\nclass A:\n    def m(self): ...\nclass B(A): ...\nclass C(A): ...\nx\n",
            ),
            ("b.py", "from a import x\nx = 1\n"),
            (
                "c.py",
                "from a import missing\nprint(missing)\nfrom b import x as y\nfrom lib import y\ny\n",
            ),
        ];
        let base = run(&files);
        let base_key = key(&base);
        assert!(base_key.iter().any(|r| r.3 == "unresolved partly-outside"));
        assert!(
            base_key
                .iter()
                .any(|r| r.3 == "unresolved name-not-in-module")
        );
        let mut ids: Vec<_> = {
            let inventory = Inventory::new(pack(), raw(&files)).expect("inventory");
            inventory.ids().collect()
        };
        ids.reverse();
        let reverse = run_in_order(&files, true);
        assert_eq!(base_key, key(&reverse));
        // The same source with blank lines and a reordered import: references compare by
        // meaning, not by byte offset.
        let permuted = [
            (
                "a.py",
                "from b import x\n\n\nclass A:\n    def m(self): ...\nclass B(A): ...\nclass C(A): ...\nx\n",
            ),
            ("b.py", "\nfrom a import x\n\nx = 1\n"),
            (
                "c.py",
                "\nfrom a import missing\n\nprint(missing)\nfrom b import x as y\n\nfrom lib import y\ny\n",
            ),
        ];
        assert_eq!(
            base.rows.len(),
            run(&permuted).rows.len(),
            "same number of references"
        );
    }
}

mod no_language_in_the_engine {
    use super::*;

    const WORDS: &[&str] = &[
        "python",
        "pyproject",
        "setuptools",
        "poetry",
        "hatch",
        "pytest",
        "pypi",
        "pip",
        "typescript",
        "javascript",
        "rust",
        "cargo",
        "golang",
        "markdown",
        "nix",
        "ruby",
        "java",
        "isinstance",
        "nonlocal",
        "__init__",
        "__enter__",
        "classmethod",
        "staticmethod",
        "dataclass",
        "typing",
        "kwargs",
        "stdlib",
        "self.",
        "super()",
    ];

    fn words(text: &str) -> impl Iterator<Item = String> + '_ {
        text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '(' || c == ')'))
            .map(str::to_lowercase)
    }

    #[test]
    fn the_source_of_the_engine_names_no_language() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut dirs = vec![dir];
        let mut files = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).expect("src reads") {
                let path = entry.expect("entry").path();
                match path.is_dir() {
                    true => dirs.push(path),
                    false => files.push(path),
                }
            }
        }
        for path in files {
            let text = std::fs::read_to_string(&path).expect("a source file reads");
            for (number, line) in text.lines().enumerate() {
                let hit = words(line).find(|w| {
                    WORDS.contains(&w.as_str())
                        && !(w == "typing" && line.contains("crate::typing"))
                });
                let module_line = line.starts_with("mod typing;") || line.contains("crate::typing");
                if let (Some(word), false) = (hit, module_line) {
                    found.push(format!("{}:{}: {word}", path.display(), number + 1));
                }
            }
        }
        assert!(
            found.is_empty(),
            "language words in the source:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn the_crate_has_no_grammar_and_no_pack_crate_as_a_dependency() {
        let manifest =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
                .expect("reads");
        let dependencies = manifest.split("[dev-dependencies]").next().expect("a part");
        for forbidden in [
            "tree-sitter-python",
            "scippy-core",
            "stack-graphs",
            "scippy-python",
        ] {
            assert!(!dependencies.contains(forbidden), "{forbidden}");
        }
        assert!(dependencies.contains("tree-sitter.workspace"));
    }
}

/// The members of the built-in classes come from the file that the pack declares them in.
mod builtin_classes {
    use super::*;

    #[test]
    fn a_builtin_that_wraps_a_function_gives_no_value_of_its_own() {
        let code = "\
class V:
    major = 1

def make():
    return V()

class C:
    parser = staticmethod(make)

    @classmethod
    def parse(cls):
        return cls.parser().major

next_in_order = super

class D(C):
    def __init__(self):
        next_in_order(D, self).__init__()
";
        // What the wrapped function returns is not followed. It is not a `staticmethod` either.
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "major", 1), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "__init__", 1), "unresolved receiver-unknown");
    }

    #[test]
    fn a_member_of_a_builtin_class_is_the_one_of_the_first_class_in_its_order() {
        let code = "\
def f(a: str, b: bool, e: ExceptionGroup, t: type):
    a.join
    b.numerator
    a.__init_subclass__
    e.message
    e.__cause__
    a.missing
    b\"\".decode
    f\"\".upper
    t\"\".upper
    1j.imag
    [].append
    {}.get
    str().lower
    type(a).lower
";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "join", 1), "builtin of str");
        // `bool` derives from `int`, and every class from `object`.
        assert_eq!(r.at("m.py", "numerator", 1), "builtin of int");
        assert_eq!(r.at("m.py", "__init_subclass__", 1), "builtin of object");
        assert_eq!(r.at("m.py", "message", 1), "builtin of BaseExceptionGroup");
        assert_eq!(r.at("m.py", "__cause__", 1), "builtin of BaseException");
        assert_eq!(r.at("m.py", "missing", 1), "unresolved member-not-found");
        assert_eq!(r.at("m.py", "decode", 1), "builtin of bytes");
        assert_eq!(r.at("m.py", "upper", 1), "builtin of str");
        assert_eq!(r.at("m.py", "upper", 2), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "imag", 1), "unresolved receiver-unknown");
        assert_eq!(r.at("m.py", "append", 1), "builtin of list");
        assert_eq!(r.at("m.py", "get", 1), "builtin of dict");
        assert_eq!(r.at("m.py", "lower", 1), "builtin of str");
        // `type(a)` is the class of `a`, which the engine does not follow.
        assert_eq!(r.at("m.py", "lower", 2), "unresolved receiver-unknown");
    }

    #[test]
    fn a_builtin_member_is_no_candidate_beside_others() {
        let code = "\
from ext import Path

class Name:
    def upper(self): ...

def f(a: str | None, b: str | bytes, c: str | Name, d: str | Path):
    a.upper
    b.upper
    c.upper
    c.lower
    d.upper
";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "upper", 1), "builtin of str");
        assert_eq!(r.at("m.py", "upper", 2), "unresolved conflicting-bindings");
        assert_eq!(r.at("m.py", "upper", 3), "unresolved partly-outside");
        assert_eq!(r.at("m.py", "lower", 1), "builtin of str");
        // `Path` can have a member of that name.
        assert_eq!(r.at("m.py", "upper", 4), "unresolved member-not-found");
    }

    #[test]
    fn a_class_of_the_project_shadows_the_builtin_of_its_name() {
        let code = "class str:\n    def join(self): ...\nstr.join\nstr.upper\n";
        let r = run(&[("m.py", code)]);
        assert_eq!(r.at("m.py", "join", 1), "m.py:join@2");
        assert_eq!(r.at("m.py", "upper", 1), "unresolved member-not-found");
    }
}
