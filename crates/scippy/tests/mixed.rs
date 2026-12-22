use std::fs;

use scippy::Scippy;
use scippy_model::{Outcome, Target};

#[test]
fn a_mixed_project_resolves_markdown_to_python_and_headings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("pkg")).unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "pub fn helper(v: i32) -> i32 { v }\n",
    )
    .unwrap();
    fs::write(
        root.join("pkg/lib.py"),
        "class Thing:\n    def run(self):\n        return 1\n",
    )
    .unwrap();
    fs::write(
        root.join("notes/Other.md"),
        "---\nid: other-id\ntags: [demo]\n---\n# My Heading!\nBody.\n",
    )
    .unwrap();
    let code = root.join("pkg/lib.py");
    let code_text = code.to_string_lossy();
    fs::write(
        root.join("notes/Home.md"),
        format!(
            "---\nid: home-id\naliases: [Start]\ntags: [demo]\n---\n# Home\n[[Other#My Heading!|other]]\n[Thing]({code_text}#L3)\n[[Start]]\n![[@pinned]]\n"
        ),
    )
    .unwrap();
    let indexed = Scippy::open(root).index().expect("mixed index runs");
    let snapshot = indexed.snapshot();
    let home = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == "notes/Home.md")
        .expect("note is in the fact set");
    assert!(
        home.references
            .iter()
            .any(|r| matches!(r.outcome, Outcome::Resolved(Target::Entity(_)))),
        "note reference resolves: {:?}",
        home.references
    );
    let resolved: Vec<_> = home
        .references
        .iter()
        .filter_map(|r| match &r.outcome {
            Outcome::Resolved(Target::Entity(id)) => snapshot.entities.get(id.0 as usize),
            _ => None,
        })
        .collect();
    assert!(
        resolved
            .iter()
            .any(|e| e.name == "Thing" || e.name == "run"),
        "note to Python declaration: {resolved:?}"
    );
    assert!(
        resolved
            .iter()
            .any(|e| e.key.own.name.contains("My Heading") || e.name.contains("My Heading")),
        "heading anchor resolves: {resolved:?}"
    );
    // The query embed is not a link reference.
    let query_hits = home
        .references
        .iter()
        .filter(|r| {
            let text = home
                .source
                .as_deref()
                .and_then(|s| s.get(r.span.start as usize..r.span.end as usize))
                .unwrap_or("");
            text.contains("@pinned")
        })
        .count();
    assert_eq!(query_hits, 0);
}
