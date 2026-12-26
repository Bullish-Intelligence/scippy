//! Tests of the binding of notes (tiers M2 to M5 and the duplicate rule).
//!
//! The tests write notes as Markdown text. A small reader in this file makes the records that
//! the Loci pack makes.

use scippy_model::{Declaration, Entity, OutlineKind, OutlineRecord, Snapshot, sha256_hex};

use super::bind_test_world::{Row, World as Base, entity, file_facts, snapshot};
use crate::*;

/// One note of a test run.
#[derive(Clone)]
struct Note {
    path: String,
    text: String,
    id: Option<String>,
}

fn note(path: &str, text: &str) -> Note {
    Note {
        path: path.into(),
        text: text.into(),
        id: None,
    }
}

impl Note {
    fn id(mut self, id: &str) -> Self {
        self.id = Some(id.into());
        self
    }
}

/// Twelve words. A section of this size is long enough to bind by its digest.
const LONG: &str = "one two three four five six seven eight nine ten eleven twelve";

fn digest(text: &str) -> (String, u32) {
    let words: Vec<&str> = text.split_whitespace().collect();
    (
        sha256_hex(words.join(" ").as_bytes())[..32].to_owned(),
        words.len() as u32,
    )
}

/// One record of a note as a declared entity of file `at`.
fn declared(at: usize, desc: &str, name: &str, kind: &str, record: OutlineRecord) -> Entity {
    entity(
        "notes",
        at,
        kind,
        name,
        format!("scip-loci loci vault . {desc}"),
        Declaration {
            container: Vec::new(),
            parent: None,
            outline: Some(record),
        },
    )
}

/// The entities of the note in file `at`, as the Loci pack gives them.
fn records(at: usize, n: &Note) -> Vec<Entity> {
    let mut symbols = vec![declared(
        at,
        &format!("{}/", n.path),
        &n.path,
        "File",
        OutlineRecord {
            kind: OutlineKind::Document,
            external_id: n.id.clone(),
            ..OutlineRecord::default()
        },
    )];
    let lines: Vec<&str> = n.text.lines().collect();
    // `(line, level, text)` of each heading.
    let heads: Vec<(usize, u8, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let level = l.chars().take_while(|c| *c == '#').count();
            (level > 0 && l[level..].starts_with(' '))
                .then(|| (i, level as u8, l[level..].trim().to_owned()))
        })
        .collect();
    let mut stack: Vec<(u8, String)> = Vec::new();
    let mut ordinals: std::collections::HashMap<(Vec<String>, String), u32> = Default::default();
    for (k, (line, level, text)) in heads.iter().enumerate() {
        while stack.last().is_some_and(|(l, _)| l >= level) {
            stack.pop();
        }
        let ancestors: Vec<String> = stack.iter().map(|(_, t)| t.clone()).collect();
        stack.push((*level, text.clone()));
        let count = ordinals
            .entry((ancestors.clone(), text.clone()))
            .or_default();
        let ordinal = *count;
        *count += 1;
        let end = heads[k + 1..]
            .iter()
            .find(|h| h.1 <= *level)
            .map_or(lines.len(), |h| h.0);
        let (section, tokens) = digest(&lines[line + 1..end].join("\n"));
        symbols.push(declared(
            at,
            &format!("{}/`{text}-{k}`.", n.path),
            text,
            "Namespace",
            OutlineRecord {
                kind: OutlineKind::Section,
                level: Some(*level),
                ancestors,
                text: Some(text.clone()),
                ordinal: Some(ordinal),
                section_digest: Some(section),
                section_tokens: Some(tokens),
                ..OutlineRecord::default()
            },
        ));
    }
    for l in &lines {
        if let Some((_, id)) = l.rsplit_once(" ^") {
            symbols.push(declared(
                at,
                &format!("{}/`^{id}`.", n.path),
                &format!("^{id}"),
                "Key",
                OutlineRecord {
                    kind: OutlineKind::Block,
                    block_id: Some(id.into()),
                    ..OutlineRecord::default()
                },
            ));
        }
    }
    symbols
}

/// A snapshot of the vault with these notes.
fn vault(notes: &[Note]) -> Snapshot {
    let files = notes.iter().map(|n| file_facts(&n.path, &n.text)).collect();
    let entities = notes
        .iter()
        .enumerate()
        .flat_map(|(at, n)| records(at, n))
        .collect();
    snapshot(files, entities, "")
}

struct World(Base);

impl std::ops::Deref for World {
    type Target = Base;
    fn deref(&self) -> &Base {
        &self.0
    }
}

impl World {
    fn new() -> Self {
        Self(Base::new())
    }

    fn publish(&mut self, notes: &[Note]) -> BindReport {
        self.0.bind(&vault(notes))
    }

    /// The one row of a kind and a name. The name of a heading is its text.
    fn row(&self, kind: &str, name: &str) -> Row {
        let mut found: Vec<Row> = self
            .rows()
            .into_iter()
            .filter(|r| r.kind == kind && r.name == name)
            .collect();
        assert_eq!(found.len(), 1, "one {kind} named {name}: {found:?}");
        found.remove(0)
    }

    fn at(&self, kind: &str, path: &str, name: &str) -> Row {
        let mut found: Vec<Row> = self
            .rows()
            .into_iter()
            .filter(|r| r.kind == kind && r.path == path && r.name == name)
            .collect();
        assert_eq!(found.len(), 1, "one {kind} {name} in {path}: {found:?}");
        found.remove(0)
    }

    fn note(&self, path: &str) -> Row {
        let mut found: Vec<Row> = self
            .rows()
            .into_iter()
            .filter(|r| r.kind == "note" && r.path == path)
            .collect();
        assert_eq!(found.len(), 1, "one note at {path}");
        found.remove(0)
    }

    fn candidates(&self, id: &str) -> Vec<String> {
        self.candidates_of(id)
    }

    fn count(&self) -> usize {
        self.rows().len()
    }
}

fn long_text(first: &str) -> String {
    format!("{first}\n\n# Top\n\n{LONG}\n\n## Sub\n\nshort ^blk1\n")
}

#[test]
fn a_run_mints_a_note_a_heading_and_a_block() {
    let mut w = World::new();
    let report = w.publish(&[note("a.md", &long_text("intro"))]);
    assert_eq!(report.minted, 4);
    let n = w.note("a.md");
    assert_eq!(n.key, "path:a.md");
    let h = w.row("heading", "Sub");
    assert_eq!(h.parent.as_deref(), Some(n.id.as_str()));
    assert_eq!(h.key, format!("{}/h2:1:3:Top3:Sub#0", n.id));
    assert_eq!(h.container, "Top");
    let b = w.row("block", "^blk1");
    assert_eq!(b.key, format!("{}/^blk1", n.id));
    let top = w.row("heading", "Top");
    assert_eq!(top.key, format!("{}/h2:0:3:Top#0", n.id));
}

#[test]
fn publishing_the_same_notes_twice_changes_nothing() {
    let mut w = World::new();
    let notes = [note("a.md", &long_text("intro"))];
    w.publish(&notes);
    let before = w.rows();
    let second = w.publish(&notes);
    assert!(second.skipped);
    let after = w.rows();
    assert_eq!(before.len(), after.len());
    assert!(after.iter().all(|r| r.state() == "matched"));
}

#[test]
fn an_edit_keeps_every_id_by_t1() {
    let mut w = World::new();
    w.publish(&[note("a.md", &long_text("intro"))]);
    let ids: Vec<String> = w.rows().into_iter().map(|r| r.id).collect();
    let report = w.publish(&[note("a.md", &long_text("a different intro"))]);
    assert_eq!(report.minted, 0);
    assert_eq!(report.bound.get("T1"), Some(&4));
    let after: Vec<String> = w.rows().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, after);
}

#[test]
fn a_rename_without_a_loci_id_binds_the_note_by_m2() {
    let mut w = World::new();
    w.publish(&[note("a.md", &long_text("intro"))]);
    let ids: Vec<String> = w.rows().into_iter().map(|r| r.id).collect();
    let report = w.publish(&[note("sub/b.md", &long_text("intro"))]);
    assert_eq!(report.minted, 0);
    assert_eq!(report.bound.get("M2"), Some(&1));
    let n = w.note("sub/b.md");
    assert_eq!(n.state(), "moved:M2");
    assert_eq!(n.id, ids[0..1].join(""));
    // The headings and the block follow the note and stay matched.
    assert_eq!(w.row("heading", "Top").state(), "matched");
    assert_eq!(w.row("heading", "Top").path, "sub/b.md");
    assert_eq!(w.row("block", "^blk1").state(), "matched");
    let after: Vec<String> = w.rows().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, after);
}

#[test]
fn a_rename_with_a_loci_id_is_matched() {
    let mut w = World::new();
    w.publish(&[note("a.md", &long_text("intro")).id("u1")]);
    let first = w.note("a.md");
    assert_eq!(first.key, "id:u1");
    // The text changes too: the file hash would not bind it.
    let report = w.publish(&[note("b.md", &long_text("new intro")).id("u1")]);
    assert_eq!(report.minted, 0);
    assert_eq!(report.bound.get("T1"), Some(&4));
    let n = w.note("b.md");
    assert_eq!(n.id, first.id);
    assert_eq!(n.state(), "matched");
}

#[test]
fn a_rename_with_an_edit_and_no_loci_id_orphans_the_note_and_its_headings() {
    let mut w = World::new();
    w.publish(&[note("a.md", &long_text("intro"))]);
    let old = w.note("a.md");
    let report = w.publish(&[note("b.md", &long_text("changed"))]);
    // The block id is unique in the vault, so the block follows to the new note (M3).
    assert_eq!(report.minted, 3);
    assert_eq!(report.bound.get("M3"), Some(&1));
    assert_eq!(w.note("a.md").state(), "orphaned");
    assert_eq!(w.note("b.md").state(), "matched");
    assert_ne!(w.note("b.md").id, old.id);
    assert_eq!(w.row("block", "^blk1").state(), "moved:M3");
    let left: Vec<(String, String)> = w
        .rows()
        .into_iter()
        .filter(|r| r.path == "a.md")
        .map(|r| (r.kind.clone(), r.state()))
        .collect();
    assert_eq!(left.len(), 3);
    assert!(left.iter().all(|(_, s)| s == "orphaned"), "{left:?}");
}

#[test]
fn m2_needs_one_candidate() {
    let mut w = World::new();
    w.publish(&[note("a.md", "same text")]);
    // The file moves to two places: a copy and a move cannot be told apart.
    w.publish(&[note("b.md", "same text"), note("c.md", "same text")]);
    let a = w.note("a.md");
    assert_eq!(a.state(), "ambiguous:M2");
    assert_eq!(w.candidates(&a.id), ["path:b.md", "path:c.md"]);
    assert_eq!(w.note("b.md").state(), "matched");
    assert_ne!(w.note("b.md").id, a.id);
}

#[test]
fn a_copy_mints_a_new_note_and_keeps_the_original() {
    let mut w = World::new();
    w.publish(&[note("a.md", "same text")]);
    let a = w.note("a.md");
    let report = w.publish(&[note("a.md", "same text"), note("b.md", "same text")]);
    assert_eq!(report.minted, 1);
    assert_eq!(w.note("a.md").id, a.id);
    assert_eq!(w.note("a.md").state(), "matched");
}

#[test]
fn adding_a_loci_id_to_a_note_binds_it_by_its_path() {
    let mut w = World::new();
    w.publish(&[note("a.md", &long_text("intro"))]);
    let before = w.note("a.md");
    let report = w.publish(&[note("a.md", &long_text("intro")).id("u1")]);
    assert_eq!(report.bound.get("T2"), Some(&1));
    let after = w.note("a.md");
    assert_eq!(after.id, before.id);
    assert_eq!(after.key, "id:u1");
    assert_eq!(after.state(), "moved:T2");
    assert_eq!(w.row("heading", "Top").state(), "matched");
}

#[test]
fn another_loci_id_at_the_same_path_is_another_note() {
    let mut w = World::new();
    w.publish(&[note("a.md", "x").id("u1")]);
    let first = w.note("a.md");
    w.publish(&[note("a.md", "y").id("u2")]);
    assert_eq!(w.count(), 2);
    assert_eq!(
        w.rows().iter().find(|r| r.id == first.id).unwrap().state(),
        "orphaned"
    );
}

#[test]
fn a_loci_id_in_two_notes_is_ignored() {
    let mut w = World::new();
    w.publish(&[note("a.md", "x").id("u1"), note("b.md", "y").id("u1")]);
    assert_eq!(w.note("a.md").key, "path:a.md");
    assert_eq!(w.note("b.md").key, "path:b.md");
    let ids = (w.note("a.md").id, w.note("b.md").id);
    let second = w.publish(&[note("a.md", "x").id("u1"), note("b.md", "y").id("u1")]);
    assert!(second.skipped);
    assert_eq!((w.note("a.md").id, w.note("b.md").id), ids);
}

#[test]
fn a_block_moves_to_another_note_by_m3() {
    let mut w = World::new();
    w.publish(&[
        note("a.md", &format!("# A\n\ntext ^blk1\n{LONG}\n")),
        note("b.md", "# B\n\nother\n"),
    ]);
    let old = w.row("block", "^blk1");
    let b = w.note("b.md");
    let report = w.publish(&[
        note("a.md", &format!("# A\n\n{LONG}\n")),
        note("b.md", "# B\n\nother\ntext ^blk1\n"),
    ]);
    assert_eq!(report.bound.get("M3"), Some(&1));
    let moved = w.row("block", "^blk1");
    assert_eq!(moved.id, old.id);
    assert_eq!(moved.state(), "moved:M3");
    assert_eq!(moved.path, "b.md");
    assert_eq!(moved.parent.as_deref(), Some(b.id.as_str()));
    assert_eq!(moved.key, format!("{}/^blk1", b.id));
}

#[test]
fn m3_leaves_a_block_id_that_two_notes_claim_ambiguous() {
    let mut w = World::new();
    w.publish(&[
        note("a.md", "# A\n\ntext ^blk1\n"),
        note("b.md", "# B\n\nx\n"),
    ]);
    let old = w.row("block", "^blk1");
    w.publish(&[
        note("a.md", "# A\n\ngone\n"),
        note("b.md", "# B\n\nx ^blk1\n"),
        note("c.md", "# C\n\ny ^blk1\n"),
    ]);
    let rows = w.rows();
    let old_row = rows.iter().find(|r| r.id == old.id).unwrap();
    assert_eq!(old_row.state(), "ambiguous:M3");
    assert_eq!(w.candidates(&old.id).len(), 2);
    // The two new blocks have ids of their own.
    assert_eq!(rows.iter().filter(|r| r.kind == "block").count(), 3);
}

#[test]
fn a_heading_that_moves_under_another_parent_with_another_section_waits_for_review() {
    let mut w = World::new();
    w.publish(&[note("a.md", "# One\n\n## Item\n\nfoo\n\n# Two\n\nbar\n")]);
    let old = w.row("heading", "Item");
    assert_eq!(old.container, "One");
    let report = w.publish(&[note(
        "a.md",
        "# One\n\nfoo\n\n# Two\n\nbar\n\n## Item\n\nchanged\n",
    )]);
    assert_eq!(report.bound.get("M4"), None);
    assert_eq!(report.minted, 1);
    let kept = w.by_id(&old.id);
    assert_eq!(kept.state(), "ambiguous:M4");
    assert_eq!(kept.container, "One");
    let new: Vec<Row> = w
        .rows()
        .into_iter()
        .filter(|r| r.name == "Item" && r.id != old.id)
        .collect();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].container, "Two");
    assert_eq!(w.candidates(&old.id), [new[0].key.clone()]);
}

#[test]
fn m4_does_not_cross_notes() {
    let mut w = World::new();
    w.publish(&[
        note("a.md", "# One\n\n## Item\n\nfoo\n"),
        note("b.md", "# Two\n\nbar\n"),
    ]);
    let old = w.row("heading", "Item");
    w.publish(&[
        note("a.md", "# One\n\nfoo\n"),
        note("b.md", "# Two\n\n## Item\n\nfoo\n"),
    ]);
    let rows = w.rows();
    assert_eq!(
        rows.iter().find(|r| r.id == old.id).unwrap().state(),
        "orphaned"
    );
}

#[test]
fn a_renamed_heading_binds_by_its_section_digest_m5() {
    let mut w = World::new();
    w.publish(&[note("a.md", &format!("# Top\n\n## Old name\n\n{LONG}\n"))]);
    let old = w.row("heading", "Old name");
    let report = w.publish(&[note("a.md", &format!("# Top\n\n## New name\n\n{LONG}\n"))]);
    assert_eq!(report.bound.get("M5"), Some(&1));
    let moved = w.row("heading", "New name");
    assert_eq!(moved.id, old.id);
    assert_eq!(moved.state(), "moved:M5");
}

#[test]
fn a_short_section_does_not_bind_by_m5() {
    let mut w = World::new();
    w.publish(&[note("a.md", "# Top\n\n## Old name\n\nshort text\n")]);
    let old = w.row("heading", "Old name");
    w.publish(&[note("a.md", "# Top\n\n## New name\n\nshort text\n")]);
    let rows = w.rows();
    assert_eq!(
        rows.iter().find(|r| r.id == old.id).unwrap().state(),
        "orphaned"
    );
    assert_ne!(w.row("heading", "New name").id, old.id);
}

#[test]
fn m5_does_not_bind_when_two_sections_have_the_same_digest() {
    let mut w = World::new();
    w.publish(&[note("a.md", &format!("# Top\n\n## Old\n\n{LONG}\n"))]);
    let old = w.row("heading", "Old");
    w.publish(&[note(
        "a.md",
        &format!("# Top\n\n## First\n\n{LONG}\n\n## Second\n\n{LONG}\n"),
    )]);
    let rows = w.rows();
    let old_row = rows.iter().find(|r| r.id == old.id).unwrap();
    assert_eq!(old_row.state(), "ambiguous:M5");
    assert_eq!(w.candidates(&old.id).len(), 2);
}

fn dup(first: &str, second: &str) -> String {
    format!("# Notes\n\n## Item\n\n{first}\n\n## Item\n\n{second}\n")
}

#[test]
fn a_duplicate_heading_inserted_above_binds_by_digest() {
    let mut w = World::new();
    w.publish(&[note("a.md", &dup("alpha alpha", "beta beta"))]);
    let n = w.note("a.md");
    let items = |w: &World| -> Vec<Row> {
        let mut v: Vec<Row> = w.rows().into_iter().filter(|r| r.name == "Item").collect();
        v.sort_by(|a, b| a.key.cmp(&b.key));
        v
    };
    let before = items(&w);
    assert_eq!(before.len(), 2);
    let (first, second) = (before[0].clone(), before[1].clone());
    assert!(first.key.ends_with("#0") && second.key.ends_with("#1"));
    // A new duplicate comes first.
    let text =
        "# Notes\n\n## Item\n\ngamma gamma\n\n## Item\n\nalpha alpha\n\n## Item\n\nbeta beta\n";
    let report = w.publish(&[note("a.md", text)]);
    assert_eq!(report.minted, 1);
    let after = items(&w);
    assert_eq!(after.len(), 3);
    let find = |id: &str| after.iter().find(|r| r.id == id).unwrap().clone();
    // Each old heading keeps its content: it moved one place or two.
    assert_eq!(
        find(&first.id).key,
        format!("{}/h2:1:5:Notes4:Item#1", n.id)
    );
    assert_eq!(
        find(&second.id).key,
        format!("{}/h2:1:5:Notes4:Item#2", n.id)
    );
    assert_eq!(find(&first.id).state(), "moved:M5");
    assert_eq!(find(&second.id).state(), "moved:M5");
}

#[test]
fn a_duplicate_heading_inserted_above_with_an_edit_is_ambiguous_not_wrong() {
    let mut w = World::new();
    w.publish(&[note("a.md", &dup("alpha alpha", "beta beta"))]);
    let old: Vec<Row> = w.rows().into_iter().filter(|r| r.name == "Item").collect();
    // The new duplicate comes first, and the old sections both change.
    let text =
        "# Notes\n\n## Item\n\ngamma gamma\n\n## Item\n\nalpha edited\n\n## Item\n\nbeta edited\n";
    w.publish(&[note("a.md", text)]);
    for o in old {
        let row = w.rows().into_iter().find(|r| r.id == o.id).unwrap();
        assert_eq!(row.state(), "ambiguous:M5", "{row:?}");
        assert_eq!(w.candidates(&o.id).len(), 3);
    }
    assert_eq!(w.rows().iter().filter(|r| r.name == "Item").count(), 5);
}

#[test]
fn an_ambiguous_heading_whose_candidates_all_bind_stays_flagged() {
    let mut w = World::new();
    w.publish(&[note("a.md", &dup("alpha alpha", "beta beta"))]);
    let old: Vec<Row> = w.rows().into_iter().filter(|r| r.name == "Item").collect();
    // Run 2: a new duplicate comes first, and the old sections change. The old headings stay
    // ambiguous, and the run mints an entity for each of the three headings.
    let two =
        "# Notes\n\n## Item\n\ngamma gamma\n\n## Item\n\nalpha edited\n\n## Item\n\nbeta edited\n";
    w.publish(&[note("a.md", two)]);
    for o in &old {
        let row = w.rows().into_iter().find(|r| r.id == o.id).unwrap();
        assert_eq!(row.state(), "ambiguous:M5");
    }
    // Run 3: an edit binds the three headings to the minted entities. The candidates stay for review.
    let three = "# Notes\n\nan intro\n\n## Item\n\ngamma gamma\n\n## Item\n\nalpha edited\n\n## Item\n\nbeta edited\n";
    let report = w.publish(&[note("a.md", three)]);
    assert_eq!(report.minted, 0);
    assert_eq!(report.orphaned, 0);
    assert_eq!(report.ambiguous, 2);
    for run in 3..=4 {
        for o in &old {
            let row = w.rows().into_iter().find(|r| r.id == o.id).unwrap();
            // The review keeps its candidates.
            assert_eq!(row.state(), "ambiguous:M5", "run {run}: {row:?}");
            assert_eq!(w.candidates(&o.id).len(), 3);
        }
        // Run 4: the same input again keeps the flag.
        w.publish(&[note("a.md", three)]);
    }
}

#[test]
fn a_duplicate_group_of_the_same_size_waits_for_review_after_an_edit_of_both() {
    let mut w = World::new();
    w.publish(&[note("a.md", &dup("alpha alpha", "beta beta"))]);
    let old: Vec<Row> = w.rows().into_iter().filter(|r| r.name == "Item").collect();
    // Both sections change, so the two headings can have changed places.
    let report = w.publish(&[note("a.md", &dup("alpha edited", "beta edited"))]);
    assert_eq!(report.minted, 2);
    assert_eq!(report.ambiguous, 2);
    for o in &old {
        assert_eq!(w.by_id(&o.id).state(), "ambiguous:M5");
        assert_eq!(w.candidates(&o.id).len(), 2);
    }
}

#[test]
fn a_duplicate_group_of_the_same_size_binds_a_swap_by_digest() {
    let mut w = World::new();
    w.publish(&[note("a.md", &dup("alpha alpha", "beta beta"))]);
    let mut old: Vec<Row> = w.rows().into_iter().filter(|r| r.name == "Item").collect();
    old.sort_by(|a, b| a.key.cmp(&b.key));
    w.publish(&[note("a.md", &dup("beta beta", "alpha alpha"))]);
    let rows = w.rows();
    let first = rows.iter().find(|r| r.id == old[0].id).unwrap();
    let second = rows.iter().find(|r| r.id == old[1].id).unwrap();
    assert!(first.key.ends_with("#1") && second.key.ends_with("#0"));
    assert_eq!(first.state(), "moved:M5");
}

#[test]
fn a_duplicate_removed_leaves_the_other_bound_by_digest() {
    let mut w = World::new();
    w.publish(&[note("a.md", &dup("alpha alpha", "beta beta"))]);
    let mut old: Vec<Row> = w.rows().into_iter().filter(|r| r.name == "Item").collect();
    old.sort_by(|a, b| a.key.cmp(&b.key));
    let text = "# Notes\n\n## Item\n\nbeta beta\n";
    w.publish(&[note("a.md", text)]);
    let rows = w.rows();
    let first = rows.iter().find(|r| r.id == old[0].id).unwrap();
    let second = rows.iter().find(|r| r.id == old[1].id).unwrap();
    assert_eq!(second.state(), "moved:M5");
    assert!(second.key.ends_with("#0"));
    assert_eq!(first.state(), "orphaned");
}

#[test]
fn a_duplicate_removed_with_no_digest_left_is_ambiguous() {
    let mut w = World::new();
    w.publish(&[note("a.md", &dup("alpha alpha", "beta beta"))]);
    let old: Vec<Row> = w.rows().into_iter().filter(|r| r.name == "Item").collect();
    w.publish(&[note("a.md", "# Notes\n\n## Item\n\ngamma gamma\n")]);
    for o in old {
        let row = w.rows().into_iter().find(|r| r.id == o.id).unwrap();
        assert_eq!(row.state(), "ambiguous:M5");
    }
}

#[test]
fn the_children_of_a_removed_note_are_orphaned() {
    let mut w = World::new();
    w.publish(&[note("a.md", &long_text("x")), note("b.md", "# B\n")]);
    w.publish(&[note("b.md", "# B\n")]);
    for r in w.rows().into_iter().filter(|r| r.path == "a.md") {
        assert_eq!(r.state(), "orphaned", "{r:?}");
    }
    assert_eq!(w.at("heading", "b.md", "B").state(), "matched");
}

#[test]
fn code_and_notes_publish_together() {
    // A note document does not make a code entity.
    let mut w = World::new();
    w.publish(&[note("a.md", "# A\n")]);
    let code: i64 = w
        .db()
        .query_row(
            "SELECT count(*) FROM entity WHERE family = 'code'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(code, 0);
}

#[test]
fn the_rebind_selects_the_family_by_the_declared_identity() {
    // The count of the entities of a family after one run over the same records.
    let count = |declared: &str, family: &str| -> i64 {
        let mut snapshot = vault(&[note("a.md", &long_text("intro"))]);
        for e in &mut snapshot.entities {
            e.family = declared.into();
        }
        let mut w = World::new();
        w.0.bind(&snapshot);
        w.db()
            .query_row(
                "SELECT count(*) FROM entity WHERE family = ?1",
                [family],
                |r| r.get(0),
            )
            .unwrap()
    };
    // A record of the notes family feeds the notes and not the code.
    assert_eq!(count("notes", "code"), 0);
    assert_eq!(count("notes", "note"), 4);
    // The same records under the code family feed the code and not the notes.
    assert_eq!(count("code", "note"), 0);
    assert!(count("code", "code") > 0);
}
