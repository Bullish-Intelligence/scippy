//! A file with a syntax error. After an error, the parser can go on with nodes that it made up and
//! that have no text. No name comes from such a node, and no broken file stops a run.

use std::fs;

use scippy::{Indexed, Scippy};
use scippy_model::LossReason;

fn index(files: &[(&str, &str)]) -> Indexed {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    Scippy::open(dir.path()).index().expect("the run ends")
}

/// The symbols of the declarations of a file, in the order of the file.
fn declared<'a>(indexed: &'a Indexed, path: &str) -> Vec<&'a str> {
    let snapshot = indexed.snapshot();
    let file = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == path)
        .expect("the file is in the index");
    let sites = file.sites.iter();
    sites
        .map(|s| snapshot.entities[s.entity.0 as usize].symbol.as_str())
        .collect()
}

/// Index `good` with and without `bad`. The broken file is reported, no name in it is empty, and
/// the declarations of the good file are those of a run without it.
fn beside(good: (&str, &str), bad: (&str, &str)) -> Indexed {
    let alone = index(&[good]);
    let both = index(&[good, bad]);
    let lost: Vec<_> = both
        .snapshot()
        .losses
        .iter()
        .map(|l| (l.path(), l.reason))
        .collect();
    assert_eq!(lost, [(Some(bad.0), LossReason::SyntaxError)], "{}", bad.1);
    assert_eq!(
        declared(&both, good.0),
        declared(&alone, good.0),
        "{}",
        bad.1
    );
    let mut entities = both.snapshot().entities.iter();
    assert!(entities.all(|e| !e.name.is_empty()), "{}", bad.1);
    assert!(!both.scip_bytes().expect("the index encodes").is_empty());
    both
}

const RUST: (&str, &str) = ("src/lib.rs", "pub fn good() {}\n");
const PYTHON: (&str, &str) = ("good.py", "def good():\n    pass\n");

#[test]
fn an_impl_block_without_its_type_keeps_its_names_to_its_file() {
    for text in ["impl<A>, N> { fn f(){} }\n", "impl<T> { fn f(){} }\n"] {
        let indexed = beside(RUST, ("src/bad.rs", text));
        let names = declared(&indexed, "src/bad.rs");
        // The module, and then `f` and what the parser read beside it.
        assert!(names.len() > 1, "{text}: {names:?}");
        assert!(
            names[1..].iter().all(|n| n.starts_with("local ")),
            "{text}: {names:?}"
        );
    }
}

#[test]
fn a_name_that_the_parser_made_up_is_no_declaration() {
    // A loop variable, the name of a pattern, and an attribute.
    for text in [
        "for in x:\n    pass\n",
        "match x:\n    case :\n        pass\n",
        "class C:\n    def f(self):\n        self. = 1\n        .y = 2\n",
    ] {
        beside(PYTHON, ("bad.py", text));
    }
}

#[test]
fn a_name_that_a_target_lacks_is_no_local() {
    beside(RUST, ("src/bad.rs", "fn f() { let (a, &mut) = x; }\n"));
}

#[test]
fn a_package_name_that_no_symbol_holds_is_reported_and_left_out() {
    let indexed = index(&[
        (
            "pyproject.toml",
            "[project]\nname = \" x\"\nversion = \".\"\n",
        ),
        PYTHON,
    ]);
    let snapshot = indexed.snapshot();
    assert!(
        snapshot
            .losses
            .iter()
            .all(|l| l.reason == LossReason::ManifestError)
    );
    assert!(!snapshot.losses.is_empty());
    assert!(
        declared(&indexed, "good.py").contains(&"scippy python workspace . good/good()."),
        "{:?}",
        declared(&indexed, "good.py")
    );
}
