//! A name that many functions bind does not make a file slow: a lookup reads the bindings around
//! its place only.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use scippy_core::ProjectRelativePath;
use scippy_engine::{Inventory, LinkedFacts, Outcome, Pack, PackSource, RawFile};

fn pack(language: &str) -> Arc<Pack> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs");
    let source = PackSource::read_dir(&dir.join(language)).expect("the pack folder reads");
    Arc::new(Pack::load(&source, &scippy_packs::grammars()).expect("the pack loads"))
}

/// The time to read and link one file, in which every reference has a target.
fn time(pack: &Arc<Pack>, path: &str, code: &str) -> Duration {
    let file = RawFile {
        path: ProjectRelativePath::new(path).expect("a project path"),
        bytes: code.as_bytes().to_vec(),
    };
    let inventory = Inventory::new(Arc::clone(pack), vec![file]).expect("one path");
    let start = Instant::now();
    let linked = LinkedFacts::link(inventory.parse().expect("the file parses"));
    let time = start.elapsed();
    let file = inventory.ids().next().expect("one file");
    for one in linked.references(file) {
        assert!(
            matches!(one.outcome(), Outcome::Resolved(_)),
            "{:?} -> {:?}",
            linked.site(file, one),
            one.outcome()
        );
    }
    time
}

/// `function` writes one function or method. Its second argument ends the names that are bound
/// often: it is empty for one name in all of the file, and a number for a name of its own.
fn one_name_costs_what_many_names_cost(
    language: &str,
    path: &str,
    head: &str,
    function: fn(usize, &dyn Fn(usize) -> String) -> String,
) {
    let pack = pack(language);
    let code = |own: bool| {
        let mut code = head.to_owned();
        for i in 0..FUNCTIONS {
            let suffix = |at: usize| match own {
                true => format!("{i}_{at}"),
                false => String::new(),
            };
            code.push_str(&function(i, &suffix));
        }
        code
    };
    let many = time(&pack, path, &code(true));
    let one = time(&pack, path, &code(false));
    // A look at each binding of the name, for each reference, takes many times this long.
    assert!(
        one < many * 3,
        "{language}: one name {one:?}, many names {many:?}"
    );
}

const FUNCTIONS: usize = 500;
/// The bindings of the name in each function, each in a scope of its own.
const SCOPES: usize = 24;

fn each(line: impl Fn(usize) -> String) -> String {
    (0..SCOPES).map(line).collect()
}

/// The plain lookup of a local.
#[test]
fn a_local_of_one_name_in_many_scopes_is_quick() {
    one_name_costs_what_many_names_cost("python", "a.py", "", |i, end| {
        let body = each(|at| {
            let x = format!("x{}", end(at));
            format!("    [{x} for {x} in p]\n")
        });
        format!("def f{i}(p):\n{body}")
    });
}

/// The lookup of the first name of a path.
#[test]
fn a_local_of_one_name_in_many_blocks_is_quick() {
    one_name_costs_what_many_names_cost("rust", "src/lib.rs", "", |i, end| {
        let body = each(|at| {
            let x = format!("x{}", end(at));
            let uses = format!(" {x};").repeat(8);
            format!("    {{ let {x} = p;{uses} }}\n")
        });
        format!("fn f{i}(p: u8) {{\n{body}}}\n")
    });
}

/// The class of a field that a method sets through its receiver.
#[test]
fn a_receiver_of_one_name_in_many_scopes_is_quick() {
    one_name_costs_what_many_names_cost("python", "a.py", "class C:\n", |i, end| {
        let s = format!("s{}", end(SCOPES));
        let fields = each(|at| format!("        {s}.a{i}_{at} = 1\n"));
        let others = each(|at| format!("        lambda s{}: 0\n", end(at)));
        format!("    def f{i}({s}):\n{fields}{others}")
    });
}
