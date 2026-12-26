use std::fs;
use std::path::Path;

use scippy::Scippy;
use scippy_model::Target;

fn rows(
    root: &Path,
    snapshot: &scippy_model::Snapshot,
    path: &str,
) -> Vec<(String, usize, Option<usize>)> {
    let file = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == path)
        .unwrap();
    let src = fs::read_to_string(root.join(path)).unwrap();
    file.references
        .iter()
        .map(|r| {
            let text = src[r.span.start as usize..r.span.end as usize].to_owned();
            let before = &src[..r.span.start as usize];
            let line = before.matches('\n').count() + 1;
            let answer = match r.outcome.target() {
                Some(Target::Entity(id)) => Some(id.0 as usize),
                _ => None,
            };
            (text, line, answer)
        })
        .collect()
}

#[test]
fn rust_pack_resolves_crate_imports_and_local_items() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/main.rs"),
        "mod util;\nmod shapes;\nuse util::helper;\nuse crate::shapes::Point;\n\nfn main() {\n    let n = helper(2);\n    let p: Point = make(n);\n}\n\nfn make(k: i32) -> Point {\n    let k = k;\n    Point { x: k }\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/util.rs"),
        "pub fn helper(v: i32) -> i32 {\n    v\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/shapes.rs"),
        "pub struct Point {\n    pub x: i32,\n}\n",
    )
    .unwrap();
    let indexed = Scippy::open(root).index().expect("rust index");
    let snapshot = indexed.snapshot();
    let rows = rows(root, snapshot, "src/main.rs");
    let target_name = |text: &str, line: usize| -> String {
        let (_, _, id) = rows
            .iter()
            .find(|(t, l, id)| t == text && *l == line && id.is_some())
            .unwrap_or_else(|| panic!("no resolved {text} line {line}: {rows:?}"));
        snapshot.entities[id.unwrap()].name.clone()
    };
    assert_eq!(target_name("helper", 7), "helper");
    assert_eq!(target_name("Point", 8), "Point");
    assert_eq!(target_name("make", 8), "make");
}

#[test]
fn rust_pack_splits_type_and_value_namespaces_and_shadows_lets() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/rust/fixtures/golden");
    let indexed = Scippy::open(&root)
        .index()
        .expect("rust fixture describes the project");
    let snapshot = indexed.snapshot();
    let rows = rows(&root, snapshot, "src/main.rs");
    let type_target = snapshot
        .entities
        .iter()
        .enumerate()
        .find(|(_, e)| e.name == "Token" && e.key.own.ns.as_str() == "type")
        .map(|(i, _)| i)
        .unwrap();
    let value_target = snapshot
        .entities
        .iter()
        .enumerate()
        .find(|(_, e)| e.name == "Token" && e.key.own.ns.as_str() == "method")
        .map(|(i, _)| i)
        .unwrap();
    assert_ne!(type_target, value_target);
    // Line 10 is `let t: Token = Token();`: annotation names the type, call names the value.
    let tokens: Vec<_> = rows
        .iter()
        .filter(|(t, l, _)| t == "Token" && *l == 10)
        .map(|r| r.2.unwrap())
        .collect();
    assert_eq!(tokens, vec![type_target, value_target]);
    let value_use = rows
        .iter()
        .find(|(t, l, _)| t == "Token" && *l == 11)
        .and_then(|r| r.2)
        .unwrap();
    assert_eq!(value_use, value_target);
    // Positional shadowing in `consume`: the RHS of `let k = k + 1` names the parameter,
    // while the final `k` names the let in the block.
    let param = rows
        .iter()
        .find(|(t, l, id)| t == "k" && *l == 23 && id.is_some())
        .map(|r| r.2.unwrap())
        .unwrap();
    let shadow = rows
        .iter()
        .find(|(t, l, id)| t == "k" && *l == 24 && id.is_some())
        .map(|r| r.2.unwrap())
        .unwrap();
    assert_ne!(param, shadow);
    assert_eq!(snapshot.entities[param].name, "k");
    assert_eq!(snapshot.entities[shadow].name, "k");
}

/// A library and a program in one crate can declare the same name. The index holds both.
#[test]
fn a_crate_with_a_library_and_a_program_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "pub fn start() {}\n").unwrap();
    fs::write(
        root.join("src/main.rs"),
        "fn start() {}\n\nfn main() {\n    start();\n}\n",
    )
    .unwrap();
    let indexed = Scippy::open(root).index().expect("rust index");
    let snapshot = indexed.snapshot();
    let (_, _, target) = rows(root, snapshot, "src/main.rs")
        .into_iter()
        .find(|(text, line, _)| text == "start" && *line == 4)
        .expect("the call");
    let main = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == "src/main.rs")
        .unwrap();
    assert!(
        main.sites
            .iter()
            .any(|s| Some(s.entity.0 as usize) == target)
    );
    let starts = snapshot.entities.iter().filter(|e| e.name == "start");
    assert_eq!(starts.count(), 2);
}
