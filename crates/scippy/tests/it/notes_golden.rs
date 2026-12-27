use std::fs;
use std::path::Path;

use scippy::Scippy;
use scippy_model::Target;
use scippy_store::{BindOptions, FixedIds, IdentityStore};

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../languages/notes/fixtures/golden")
}

#[test]
fn the_owner_shaped_notes_fixture_is_indexed_to_a_golden_fact_set() {
    let indexed = Scippy::open(fixture())
        .index()
        .expect("notes fixture indexes");
    let snapshot = indexed.snapshot();
    let home = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == "notes/Home.md")
        .expect("home");
    let src = std::fs::read_to_string(fixture().join("notes/Home.md")).unwrap();
    let mut resolved = Vec::new();
    for reference in &home.references {
        let text = &src[reference.span.start as usize..reference.span.end as usize];
        if let Some(Target::Entity(id)) = reference.outcome.target() {
            resolved.push((
                text.to_owned(),
                snapshot.entities[id.0 as usize].name.clone(),
            ));
        }
        assert!(!text.contains("@pinned"), "query embed is no link: {text}");
    }
    assert!(resolved.iter().any(|(_, name)| name.contains("Project")));
    assert!(resolved.iter().any(|(_, name)| name.contains("My Heading")));
    assert!(resolved.iter().any(|(_, name)| name == "run"));
    assert!(resolved.iter().any(|(_, name)| name.contains("Home")));
    let old = snapshot
        .entities
        .iter()
        .find(|e| e.name == "notes/Archive/Old Note.md")
        .expect("old note module");
    assert_eq!(
        old.key.own.discriminator.as_deref(),
        Some("old-loci-id"),
        "loci.id is read as the explicit external id"
    );
    let project = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == "notes/Projects/Project.md")
        .unwrap();
    let psrc = std::fs::read_to_string(fixture().join("notes/Projects/Project.md")).unwrap();
    let project_resolved: Vec<_> = project
        .references
        .iter()
        .filter_map(|r| match r.outcome.target() {
            Some(Target::Entity(id)) => Some(snapshot.entities[id.0 as usize].name.clone()),
            _ => None,
        })
        .collect();
    assert!(
        project_resolved.iter().any(|n| n.contains("block")),
        "block anchor link resolves: {project_resolved:?}"
    );
    assert!(project.references.iter().all(|r| {
        let text = &psrc[r.span.start as usize..r.span.end as usize];
        !text.contains("Projects/Project")
            || !psrc[..r.span.start as usize].ends_with("```python\n")
    }));
    assert!(
        !project
            .references
            .iter()
            .any(|r| psrc[r.span.start as usize..r.span.end as usize].contains("Projects/Project")),
        "code fence is opaque"
    );
}

#[test]
fn annotations_survive_a_markdown_note_rename_with_an_explicit_id() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("vault");
    fs::create_dir_all(root.join("notes")).unwrap();
    fs::write(
        root.join("notes/Old.md"),
        "---\nid: keep-id\ntags: [demo]\n---\n# Old\nSee [[Home]] and [code](../app.py#L1).\n",
    )
    .unwrap();
    fs::write(root.join("notes/Home.md"), "# Home\n").unwrap();
    fs::write(root.join("app.py"), "def alpha():\n    return 1\n").unwrap();
    let one = Scippy::open(&root).index().expect("first index");
    let mut store = IdentityStore::open(dir.path().join("identity.db")).unwrap();
    let ids = FixedIds::default();
    store
        .bind(one.snapshot(), &BindOptions::new("vault-1"), &ids)
        .unwrap();
    let note = store.resolve("notes/Old.md").unwrap();
    let annotation = store
        .add(&ids, "notes/Old.md", "keep this note", None, None)
        .unwrap();
    fs::remove_file(root.join("notes/Old.md")).unwrap();
    fs::write(
        root.join("notes/New.md"),
        "---\nid: keep-id\ntags: [demo]\n---\n# Renamed\nSee [[Home]] and [code](../app.py#L1).\n",
    )
    .unwrap();
    let two = Scippy::open(&root).index().expect("second index");
    store
        .bind(two.snapshot(), &BindOptions::new("vault-2"), &ids)
        .unwrap();
    let after = store.resolve("notes/New.md").unwrap();
    assert_eq!(after.id, note.id);
    let detail = store.detail(&note.id).unwrap();
    assert!(detail.annotations.iter().any(|a| a.id == annotation.id));
}

/// A note with no front matter starts with its text: a heading or a block on the first line
/// counts. Two notes whose names differ only by a second extension stay apart.
#[test]
fn the_first_line_of_a_note_counts_and_similar_names_stay_apart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("Top.md"), "# First\n\ntext\n").unwrap();
    fs::write(root.join("Block.md"), "text ^one\n").unwrap();
    fs::write(root.join("Top.md.md"), "# Other\n").unwrap();
    fs::write(root.join("Links.md"), "[[Top#First]] and [[Block#^one]]\n").unwrap();
    let indexed = Scippy::open(root).index().expect("the notes index");
    let snapshot = indexed.snapshot();
    let links = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == "Links.md")
        .unwrap();
    let targets: Vec<&str> = links
        .references
        .iter()
        .filter_map(|r| match r.outcome.target() {
            Some(Target::Entity(id)) => Some(snapshot.entities[id.0 as usize].name.as_str()),
            _ => None,
        })
        .collect();
    assert!(targets.contains(&"First"), "{targets:?}");
    assert!(targets.iter().any(|t| t.contains("one")), "{targets:?}");
}

/// A heading of a note and a note in the folder of the same name are two things, and so are two
/// headings that differ only in a character that a symbol has to quote.
#[test]
fn a_heading_and_a_note_with_one_path_have_two_symbols() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("a")).unwrap();
    fs::write(root.join("a.md"), "# b\n\n# x/y\n\n# x_y\n\ntext ^b\n").unwrap();
    fs::write(root.join("a/b.md"), "# c\n").unwrap();
    let indexed = Scippy::open(root).index().expect("the notes index");
    let symbols: Vec<&str> = indexed
        .snapshot()
        .entities
        .iter()
        .map(|e| {
            e.symbol
                .trim_start_matches("scippy notes workspace . notes/")
        })
        .collect();
    for symbol in [
        "a/",
        "a/b#",
        "a/`x/y`#",
        "a/x_y#",
        "a/`block:b`.",
        "a/b/",
        "a/b/c#",
    ] {
        assert!(symbols.contains(&symbol), "{symbol}: {symbols:?}");
    }
}
