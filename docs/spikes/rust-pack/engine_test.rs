//! The Rust pack on the engine: a reference resolves to its declaration across two files.

use std::sync::Arc;

use scippy_engine::{Inventory, LinkedFacts, Outcome, Pack, RawFile, Target};
use scippy_model::ProjectRelativePath;

/// Every reference as `path:text -> answer`.
fn answers(files: &[(&str, &str)]) -> Vec<String> {
    let pack = Pack::load(&scippy_rust::pack_source(), &scippy_rust::grammars())
        .unwrap_or_else(|e| panic!("the pack loads: {e}"));
    let raw = files
        .iter()
        .map(|(p, t)| RawFile {
            path: ProjectRelativePath::new(p).expect("a project path"),
            bytes: t.as_bytes().to_vec(),
        })
        .collect();
    let inventory = Inventory::new(Arc::new(pack), raw).expect("no path twice");
    let linked = LinkedFacts::link(inventory.parse().expect("every file parses"));
    let site = |id: scippy_engine::DefId| {
        let d = linked.declaration(id).expect("a declaration");
        let text = linked.file(id.file()).text();
        let line = text[..d.name_span.start as usize].matches('\n').count() + 1;
        format!("{}:{}@{line}", inventory.file(id.file()).path(), d.name)
    };
    let mut out = Vec::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => {
                    e.sites().iter().map(|s| site(*s)).collect::<Vec<_>>().join("+")
                }
                Outcome::Resolved(Target::Module(f)) => format!("module {}", inventory.file(*f).path()),
                Outcome::Resolved(Target::Builtin(_)) => "builtin".to_owned(),
                Outcome::Ambiguous(_) => "ambiguous".to_owned(),
                Outcome::Unresolved(r) => format!("unresolved {}", r.code()),
            };
            let s = linked.site(id, one);
            out.push(format!("{}:{} -> {answer}", inventory.file(id).path(), s.text));
        }
    }
    out
}

#[test]
fn a_use_resolves_across_files() {
    let got = answers(&[
        (
            "src/main.rs",
            "mod util;\nuse util::helper;\nuse crate::shapes::Point;\n\nfn main() {\n    let n = helper(2);\n    let p: Point = make(n);\n}\n\nfn make(k: i32) -> Point {\n    let k = k;\n    Point { x: k }\n}\n",
        ),
        ("src/util.rs", "pub fn helper(v: i32) -> i32 {\n    v\n}\n"),
        ("src/shapes.rs", "pub struct Point {\n    pub x: i32,\n}\n"),
    ]);
    for line in &got {
        eprintln!("{line}");
    }
    let has = |want: &str| got.iter().any(|g| g == want);
    assert!(has("src/main.rs:helper -> src/util.rs:helper@1"), "cross-file fn via use");
    assert!(has("src/main.rs:Point -> src/shapes.rs:Point@1"), "cross-file struct via use crate::");
    assert!(has("src/main.rs:make -> src/main.rs:make@10"), "item seen before its place");
    assert!(has("src/util.rs:v -> src/util.rs:v@1"), "parameter");
}
