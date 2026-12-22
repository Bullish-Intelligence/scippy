//! Does the outcome of a reference depend on which other references the link resolved first?

use std::path::Path;
use std::sync::Arc;

use scippy_engine::{
    Grammar, Grammars, Inventory, LinkedFacts, Outcome, Pack, PackSource, RawFile, Target,
};
use scippy_model::ProjectRelativePath;

fn pack() -> Arc<Pack> {
    let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/python");
    let source = PackSource::read_dir(&dir).expect("the pack folder reads");
    Arc::new(Pack::load(&source, &grammars).expect("the pack loads"))
}

/// (path, text, answer) for every reference.
fn run(files: &[(&str, &str)]) -> Vec<(String, String, String)> {
    let raw = files
        .iter()
        .map(|(path, text)| RawFile {
            path: ProjectRelativePath::new(path).expect("a project path"),
            bytes: text.as_bytes().to_vec(),
        })
        .collect();
    let inventory = Inventory::new(pack(), raw).expect("no path twice");
    let linked = LinkedFacts::link(inventory.parse().expect("every file parses"));
    let mut rows = Vec::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let site = linked.site(id, one);
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => {
                    let d = linked.declaration(e.sites()[0]).expect("a declaration");
                    format!("resolved {}", d.name)
                }
                Outcome::Resolved(_) => "resolved other".to_owned(),
                Outcome::Ambiguous(_) => "ambiguous".to_owned(),
                Outcome::Unresolved(reason) => format!("unresolved {}", reason.code()),
            };
            rows.push((
                inventory.file(id).path().to_string(),
                site.text.to_owned(),
                answer,
            ));
        }
    }
    rows
}

/// The answer of the `nth` (from 1) reference `text` that follows the reference `after` in `path`.
fn member_after(rows: &[(String, String, String)], path: &str, after: &str, text: &str) -> String {
    let at = rows
        .iter()
        .rposition(|r| r.0 == path && r.1 == after)
        .unwrap_or_else(|| panic!("no reference {after} in {path}"));
    assert_eq!(rows[at + 1].1, text, "the reference after {after}");
    rows[at + 1].2.clone()
}

fn value_chain(n: usize) -> String {
    let mut code = String::from("class A:\n    def m(self): ...\nx0 = A()\n");
    for i in 1..=n {
        code.push_str(&format!("x{i} = x{}\n", i - 1));
    }
    code
}

/// `def_ty` memo: two statements that do not affect each other, in both orders.
#[test]
fn value_chain_statement_order() {
    let first = run(&[("m.py", &(value_chain(30) + "x30.m()\nx15.m()\n"))]);
    let second = run(&[("m.py", &(value_chain(30) + "x15.m()\nx30.m()\n"))]);
    let alone = run(&[("m.py", &(value_chain(30) + "x15.m()\n"))]);
    let a = (
        member_after(&first, "m.py", "x15", "m"),
        member_after(&first, "m.py", "x30", "m"),
    );
    let b = (
        member_after(&second, "m.py", "x15", "m"),
        member_after(&second, "m.py", "x30", "m"),
    );
    eprintln!("x30 first : x15.m = {}, x30.m = {}", a.0, a.1);
    eprintln!("x15 first : x15.m = {}, x30.m = {}", b.0, b.1);
    eprintln!(
        "x15 alone : x15.m = {}",
        member_after(&alone, "m.py", "x15", "m")
    );
    assert_eq!(a, b);
}

/// `def_ty` memo: the same three files, and only the names of two files change.
#[test]
fn value_chain_file_order() {
    let chain = value_chain(30);
    let deep = "from chain import x30\nx30.m()\n";
    let shallow = "from chain import x15\nx15.m()\n";
    let first = run(&[("chain.py", &chain), ("p.py", deep), ("q.py", shallow)]);
    let second = run(&[("chain.py", &chain), ("q.py", deep), ("p.py", shallow)]);
    let a = member_after(&first, "q.py", "x15", "m");
    let b = member_after(&second, "p.py", "x15", "m");
    eprintln!(
        "deep file first : x15.m = {a}; x30.m = {}",
        member_after(&first, "p.py", "x30", "m")
    );
    eprintln!(
        "shallow file first : x15.m = {b}; x30.m = {}",
        member_after(&second, "q.py", "x30", "m")
    );
    assert_eq!(a, b);
}

fn class_chain(n: usize) -> String {
    let mut code = String::from("class C0:\n    def m(self): ...\n");
    for i in 1..=n {
        code.push_str(&format!("class C{i}(C{}): ...\n", i - 1));
    }
    code
}

/// `class_order` memo: two statements in both orders.
#[test]
fn class_chain_statement_order() {
    let head = class_chain(60) + "def g(a: C60, b: C30):\n";
    let first = run(&[("m.py", &(head.clone() + "    a.m()\n    b.m()\n"))]);
    let second = run(&[("m.py", &(head + "    b.m()\n    a.m()\n"))]);
    let a = (
        member_after(&first, "m.py", "b", "m"),
        member_after(&first, "m.py", "a", "m"),
    );
    let b = (
        member_after(&second, "m.py", "b", "m"),
        member_after(&second, "m.py", "a", "m"),
    );
    eprintln!("C60 first : b.m = {}, a.m = {}", a.0, a.1);
    eprintln!("C30 first : b.m = {}, a.m = {}", b.0, b.1);
    assert_eq!(a, b);
}

/// The type depth leaks into the base depth: a hierarchy of three classes gets "too deep" for good
/// when the first caller that asks for its order is deep in a chain of values. Only the name of
/// the file with the deep use changes: `a.py` comes before `m.py`, and `z.py` after it.
#[test]
fn a_shallow_hierarchy_first_reached_from_a_deep_value() {
    let mut differs = Vec::new();
    for n in 8..=20 {
        let mut chain = String::from(
            "class E:\n    def n(self): ...\nclass A:\n    f: E\nclass B(A): ...\nclass D(B): ...\nd = D()\ny0 = d.f\n",
        );
        for i in 1..=n {
            chain.push_str(&format!("y{i} = y{}\n", i - 1));
        }
        let deep = format!("from m import y{n}\ny{n}.n()\n");
        let first = run(&[("a.py", &deep), ("m.py", &chain)]);
        let second = run(&[("z.py", &deep), ("m.py", &chain)]);
        let a = member_after(&first, "m.py", "d", "f");
        let b = member_after(&second, "m.py", "d", "f");
        let y = format!("y{n}");
        eprintln!(
            "n={n} deep use in a.py: d.f = {a}, y.n = {} | in z.py: d.f = {b}, y.n = {}",
            member_after(&first, "a.py", &y, "n"),
            member_after(&second, "z.py", &y, "n")
        );
        if a != b {
            differs.push(n);
        }
    }
    assert!(
        differs.is_empty(),
        "the file name changes `d.f` in m.py for chains of {differs:?}"
    );
}

/// A cycle of two declarations: the one that the search meets in progress keeps what it saw of
/// the half-made other one. Only the place of `n.foo` in the loop changes.
#[test]
fn value_cycle_entry_order() {
    let first = run(&[(
        "m.py",
        "for _ in range(3):\n    n.foo\n    m = n\n    n: m.b = 0\nm.zed\n",
    )]);
    let second = run(&[(
        "m.py",
        "for _ in range(3):\n    m = n\n    n: m.b = 0\n    n.foo\nm.zed\n",
    )]);
    for (name, rows) in [("n.foo first", &first), ("n.foo last", &second)] {
        for r in rows.iter() {
            eprintln!("  {name}: {} -> {}", r.1, r.2);
        }
    }
    let a = member_after(&first, "m.py", "m", "zed");
    let b = member_after(&second, "m.py", "m", "zed");
    assert_eq!(a, b);
}

/// The reason at the limit: a chain of values against a chain of aliases of the same length.
#[test]
fn the_reason_at_the_limit_is_the_same_for_values_and_annotations() {
    let values = run(&[("m.py", &(value_chain(60) + "x60.m()\n"))]);
    let mut code = String::from("class A:\n    def m(self): ...\nT0 = A\n");
    for i in 1..=60 {
        code.push_str(&format!("T{i} = T{}\n", i - 1));
    }
    code.push_str("def g(a: T60, b: T5):\n    a.m()\n    b.m()\n");
    let aliases = run(&[("m.py", &code)]);
    let v = member_after(&values, "m.py", "x60", "m");
    let a = member_after(&aliases, "m.py", "a", "m");
    eprintln!("value chain of 60 : {v}");
    eprintln!(
        "alias chain of 60 : {a}; alias chain of 5 : {}",
        member_after(&aliases, "m.py", "b", "m")
    );
    assert_eq!(v, a);
}

/// A method that clears its receiver at the end still declares the fields that it set before.
/// The two bindings of `self` are equally visible, so their order decides.
#[test]
fn a_cleared_receiver_declares_the_same_fields_in_every_run() {
    let code = "class C:\n    def set(self):\n        self.msg = 1\n        self = None\n    def get(self):\n        self.msg\n";
    for _ in 0..16 {
        let rows = run(&[("m.py", code)]);
        let msg: Vec<&str> = rows
            .iter()
            .filter(|r| r.1 == "msg")
            .map(|r| r.2.as_str())
            .collect();
        assert_eq!(msg, ["resolved msg"]);
    }
}

/// Two parts of a union can iterate through the same class. That is no cycle.
#[test]
fn two_iterables_that_share_an_iterator_keep_its_element() {
    let code = "class C:\n    def go(self): ...\nclass It:\n    def __iter__(self) -> \"list[C]\": ...\nclass A:\n    def __iter__(self) -> It: ...\nclass B:\n    def __iter__(self) -> It: ...\ndef f(x: A | B):\n    for item in x:\n        item.go()\n";
    let rows = run(&[("m.py", code)]);
    assert_eq!(member_after(&rows, "m.py", "item", "go"), "resolved go");
}

/// Each call doubles the written type. The arguments become unknown, and the class stays known.
#[test]
fn a_type_that_doubles_at_each_call_keeps_its_class() {
    let mut code =
        String::from("class A:\n    def wrap(self) -> \"A[Self, Self]\": ...\nx0 = A()\n");
    for i in 1..=40 {
        code.push_str(&format!("x{i} = x{}.wrap()\n", i - 1));
    }
    code.push_str("x40.wrap()\n");
    let rows = run(&[("m.py", &code)]);
    assert_eq!(member_after(&rows, "m.py", "x40", "wrap"), "resolved wrap");
}
