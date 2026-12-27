//! Annotations on real files: write a project, annotate it, edit it, and publish again.
//!
//! An annotation never moves to unrelated code or notes, and it is never lost. When the store is
//! not sure, the annotation stays on its durable id for review.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use scippy::{Databases, Error, Published, Scippy};
use scippy_store::{AnnotationFilter, BindOutcome, FixedIds, IdentityStore, StoreError};

/// One project folder with its databases.
struct Project {
    scratch: tempfile::TempDir,
    root: PathBuf,
    databases: Databases,
    ids: FixedIds,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        fs::create_dir(&root).unwrap();
        let databases = Databases::new(scratch.path().join("facts.db"));
        let project = Self {
            scratch,
            root,
            databases,
            ids: FixedIds::default(),
        };
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    /// A project that is published once, with one annotation at each locator.
    fn annotated(files: &[(&str, &str)], locators: &[&str]) -> Self {
        let project = Self::new(files);
        project.publish();
        for locator in locators {
            project.annotate(locator);
        }
        project
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn remove(&self, path: &str) {
        fs::remove_file(self.root.join(path)).unwrap();
    }

    /// The path of the identity database.
    fn identity(&self) -> &Path {
        self.databases.identity.as_deref().unwrap()
    }

    fn try_publish(&self) -> Result<Published, Error> {
        let indexed = Scippy::open(&self.root).index().unwrap();
        indexed.publish_with_ids(&self.databases, &self.ids)
    }

    fn publish(&self) -> Published {
        self.try_publish().unwrap()
    }

    fn store(&self) -> IdentityStore {
        IdentityStore::open(self.identity()).unwrap()
    }

    /// Annotate the entity at `locator`. The text of the annotation is the locator.
    fn annotate(&self, locator: &str) {
        self.store()
            .add(&self.ids, locator, locator, None, None)
            .unwrap_or_else(|e| panic!("cannot annotate {locator}: {e}"));
    }

    /// Where the annotation with this text is now: the state, the path, and the names.
    fn place(&self, text: &str) -> String {
        place(&self.store(), text)
    }

    /// The candidate keys of the entity of an annotation.
    fn candidates(&self, text: &str) -> Vec<String> {
        let store = self.store();
        let id = entity_of(&store, text);
        store
            .detail(&id)
            .unwrap()
            .outcome
            .map(|o| o.candidates)
            .unwrap_or_default()
    }

    /// The rows of the identity tables that hold entities and annotations.
    fn rows(&self) -> Vec<String> {
        let db = Connection::open(self.identity()).unwrap();
        let mut out = Vec::new();
        for table in ["entity", "locator", "outcome", "veto", "annotation", "meta"] {
            let mut st = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = st.column_count();
            let mut rows = st.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let values: Vec<String> = (0..columns)
                    .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                    .collect();
                out.push(format!("{table} {}", values.join(" | ")));
            }
        }
        out.sort();
        out
    }
}

/// The durable id of the entity that holds the annotation with this text.
fn entity_of(store: &IdentityStore, text: &str) -> String {
    let found: Vec<String> = store
        .list(&AnnotationFilter::default())
        .unwrap()
        .into_iter()
        .filter(|a| a.annotation.body == text)
        .map(|a| a.annotation.entity_id)
        .collect();
    assert_eq!(found.len(), 1, "one annotation `{text}`: {found:?}");
    found[0].clone()
}

fn place(store: &IdentityStore, text: &str) -> String {
    let detail = store.detail(&entity_of(store, text)).unwrap();
    let state = match (detail.state(), detail.outcome.as_ref().and_then(|o| o.tier)) {
        (BindOutcome::Matched, _) => "matched".to_owned(),
        (state, Some(tier)) => format!("{}:{}", state.as_str(), tier.as_str()),
        (state, None) => state.as_str().to_owned(),
    };
    let locator = detail.locator().unwrap();
    let mut names: Vec<&str> = locator
        .container
        .split('\u{1f}')
        .filter(|n| !n.is_empty())
        .collect();
    names.push(&locator.name);
    format!("{state} {} {}", locator.path, names.join("/"))
}

/// A function whose body is long enough to bind by its digest.
fn function(name: &str) -> String {
    format!(
        "def {name}(x, y):\n    total = 0\n    for item in x:\n        total += item * y\n    return total\n"
    )
}

const ID_1: &str = "0190a1b2-0000-7000-8000-000000000001";
const ID_2: &str = "0190a1b2-0000-7000-8000-000000000002";
/// A section body of ten words or more: long enough to bind by its digest.
const LONG: &str = "one two three four five six seven eight nine ten eleven twelve";

fn with_id(id: &str, text: &str) -> String {
    format!("---\nloci.id: {id}\n---\n{text}")
}

fn note(first: &str) -> String {
    format!("# Top\n\n{first}\n\n## Sub\n\ntext {LONG} ^blk1\n")
}

// ---- Code: moves and edits ----

#[test]
fn a_function_that_moves_to_another_file_keeps_its_annotations() {
    let p = Project::annotated(
        &[("a.py", &function("alpha")), ("b.py", "z = 1\n")],
        &["a.py::alpha", "a.py::alpha.x"],
    );
    p.write("a.py", "y = 1\n");
    p.write("b.py", &format!("z = 1\n\n{}", function("alpha")));
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "moved:T3 b.py alpha");
    assert_eq!(p.place("a.py::alpha.x"), "matched b.py alpha/x");
}

#[test]
fn a_renamed_file_keeps_its_annotations() {
    let text = format!("LIMIT = 3\n\n{}", function("alpha"));
    let p = Project::annotated(
        &[("a.py", &text)],
        &["a.py::", "a.py::LIMIT", "a.py::alpha"],
    );
    p.remove("a.py");
    p.write("sub/z.py", &text);
    p.publish();
    assert_eq!(p.place("a.py::"), "moved:T2f sub/z.py z");
    assert_eq!(p.place("a.py::LIMIT"), "moved:T2f sub/z.py LIMIT");
    assert_eq!(p.place("a.py::alpha"), "moved:T2f sub/z.py alpha");
}

#[test]
fn a_renamed_and_rewritten_function_keeps_its_annotation_for_review() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    p.write(
        "a.py",
        "def beta(q):\n    return [q for q in range(9) if q]\n",
    );
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha");
}

#[test]
fn a_method_with_a_body_of_its_own_follows_to_another_class() {
    let run = "    def run(self, x):\n        total = 0\n        for item in x:\n            total += item\n        return total\n";
    let p = Project::annotated(
        &[("a.py", &format!("class A:\n{run}\nclass B:\n    pass\n"))],
        &["a.py::A.run"],
    );
    p.write("a.py", &format!("class A:\n    pass\n\nclass B:\n{run}"));
    p.publish();
    assert_eq!(p.place("a.py::A.run"), "moved:T2 a.py B/run");
}

#[test]
fn a_short_method_does_not_follow_to_another_class() {
    let p = Project::annotated(
        &[(
            "a.py",
            "class A:\n    def run(self):\n        return 1\n\nclass B:\n    pass\n",
        )],
        &["a.py::A.run"],
    );
    p.write(
        "a.py",
        "class A:\n    pass\n\nclass B:\n    def run(self):\n        return 1\n",
    );
    p.publish();
    assert_eq!(p.place("a.py::A.run"), "orphaned a.py A/run");
}

// ---- Code: unrelated declarations ----

#[test]
fn a_trivial_body_never_moves_an_annotation() {
    for other in ["a.py", "z.py"] {
        let p = Project::annotated(&[("a.py", "def alpha():\n    pass\n")], &["a.py::alpha"]);
        p.remove("a.py");
        p.write(other, "def beta():\n    pass\n");
        p.publish();
        assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha", "{other}");
    }
}

#[test]
fn an_equal_signature_never_moves_an_annotation_to_another_name() {
    for other in ["a.py", "z.py"] {
        let p = Project::annotated(
            &[("a.py", "def alpha(x, y):\n    return send_email(x, y)\n")],
            &["a.py::alpha"],
        );
        p.remove("a.py");
        p.write(
            other,
            "def beta(x, y):\n    delete_database()\n    return 0\n",
        );
        p.publish();
        assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha", "{other}");
    }
}

#[test]
fn an_equal_body_does_not_move_an_annotation_while_the_original_stays() {
    let p = Project::annotated(&[("m.py", &function("alpha"))], &["m.py::alpha"]);
    p.write(
        "m.py",
        &format!("{}\n{}", function("aaa"), function("alpha")),
    );
    p.write("a.py", &function("alpha"));
    p.publish();
    assert_eq!(p.place("m.py::alpha"), "matched m.py alpha");
}

#[test]
fn a_replaced_variable_keeps_its_annotation_for_review() {
    let p = Project::annotated(&[("a.py", "timeout = 30\n")], &["a.py::timeout"]);
    p.write("a.py", "password = 'x'\n");
    p.publish();
    assert_eq!(p.place("a.py::timeout"), "orphaned a.py timeout");
}

// ---- Code: review ----

#[test]
fn two_equal_candidates_leave_the_annotation_for_review_and_accept_and_reject_work() {
    let two = || {
        let p = Project::annotated(&[("p.py", &function("alpha"))], &["p.py::alpha"]);
        p.remove("p.py");
        p.write("q.py", &function("alpha"));
        p.write("r.py", &function("alpha"));
        p.publish();
        assert_eq!(p.place("p.py::alpha"), "ambiguous:T3 p.py alpha");
        assert_eq!(p.candidates("p.py::alpha").len(), 2);
        p
    };

    let accepted = two();
    let id = entity_of(&accepted.store(), "p.py::alpha");
    let candidate = accepted.candidates("p.py::alpha")[1].clone();
    accepted.store().accept(&id, Some(&candidate)).unwrap();
    assert_eq!(accepted.place("p.py::alpha"), "matched r.py alpha");
    accepted.publish();
    assert_eq!(accepted.place("p.py::alpha"), "matched r.py alpha");

    let rejected = two();
    let id = entity_of(&rejected.store(), "p.py::alpha");
    rejected.store().reject(&id).unwrap();
    rejected.write("other.py", "z = 1\n");
    rejected.publish();
    assert_eq!(rejected.place("p.py::alpha"), "orphaned p.py alpha");
}

#[test]
fn a_rejected_move_does_not_return() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    p.write("a.py", &function("beta"));
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "moved:T5 a.py beta");
    let id = entity_of(&p.store(), "a.py::alpha");
    p.store().reject(&id).unwrap();
    assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha");
    for n in 0..3 {
        // Each publish reads another input, and each call opens the store again.
        p.write("a.py", &format!("{}# {n}\n", function("beta")));
        p.publish();
        assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha", "run {n}");
    }
}

/// The declaration that a rejected entity leaves gets an entity of its own, also when no file
/// changes.
#[test]
fn a_rejected_declaration_can_be_annotated_after_the_next_publish() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    p.write("a.py", &function("beta"));
    p.publish();
    p.store().reject("a.py::beta").unwrap();
    p.publish();
    p.annotate("a.py::beta");
    assert_eq!(p.place("a.py::beta"), "matched a.py beta");
    assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha");
}

/// Two lost entities can have the key of the candidate. Only the declaration of today counts.
#[test]
fn a_lost_entity_with_the_same_key_does_not_block_an_accept() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    let another = "def alpha(q, r):\n    while q < r:\n        q = q * 3 - r + len(str(q))\n    return [q, r]\n";
    for text in ["z = 1\n", &other_alpha(), "z = 2\n", another] {
        p.write("a.py", text);
        p.publish();
    }
    let id = entity_of(&p.store(), "a.py::alpha");
    let key = p.candidates("a.py::alpha").remove(0);
    p.store().accept(&id, Some(&key)).unwrap();
    assert_eq!(p.place("a.py::alpha"), "matched a.py alpha");
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "matched a.py alpha");
}

#[test]
fn a_deleted_and_restored_declaration_gets_its_annotation_back() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    let id = entity_of(&p.store(), "a.py::alpha");
    p.write("a.py", "y = 1\n");
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha");
    p.write("a.py", &function("alpha"));
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "matched a.py alpha");
    assert_eq!(entity_of(&p.store(), "a.py::alpha"), id);
}

#[test]
fn a_parameter_stays_with_its_function_and_a_renamed_one_is_orphaned() {
    let p = Project::annotated(
        &[("a.py", &function("alpha"))],
        &["a.py::alpha.x", "a.py::alpha.y"],
    );
    p.write("a.py", &function("alpha").replace('y', "factor"));
    p.publish();
    assert_eq!(p.place("a.py::alpha.x"), "matched a.py alpha/x");
    assert_eq!(p.place("a.py::alpha.y"), "orphaned a.py alpha/y");
}

// ---- Two roots ----

#[test]
fn another_project_root_is_refused_until_the_caller_replaces_the_root_set() {
    let first = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    let second = first.scratch.path().join("second");
    fs::create_dir(&second).unwrap();
    fs::write(second.join("a.py"), function("alpha")).unwrap();
    let rows = first.rows();
    let facts = fs::read(&first.databases.facts).unwrap();
    let indexed = Scippy::open(&second).index().unwrap();
    let mut databases = first.databases.clone();
    let refused = indexed.publish_with_ids(&databases, &first.ids);
    assert!(
        matches!(
            refused,
            Err(Error::Store(StoreError::RootSetMismatch { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(first.rows(), rows);
    assert_eq!(fs::read(&first.databases.facts).unwrap(), facts);
    databases.replace_root_set = true;
    indexed.publish_with_ids(&databases, &first.ids).unwrap();
    assert_eq!(first.place("a.py::alpha"), "matched a.py alpha");
}

#[test]
fn an_unchanged_project_is_published_once() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    let rows = p.rows();
    let again = p.publish();
    assert!(
        again.bind.as_ref().unwrap().skipped && again.skipped,
        "{again:?}"
    );
    assert_eq!(p.rows(), rows);
}

// ---- Rust ----

fn rust_function(name: &str) -> String {
    format!(
        "pub fn {name}(items: &[u32]) -> u32 {{\n    let mut total = 0;\n    for item in items {{\n        total += item * 2 + 1;\n    }}\n    total\n}}\n"
    )
}

const CARGO: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

#[test]
fn a_rust_function_that_moves_between_modules_keeps_its_annotation() {
    let p = Project::annotated(
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            ("src/a.rs", &rust_function("sum")),
            ("src/b.rs", "pub const K: u32 = 1;\n"),
        ],
        &["src/a.rs::sum"],
    );
    p.write("src/a.rs", "pub const L: u32 = 2;\n");
    p.write(
        "src/b.rs",
        &format!("pub const K: u32 = 1;\n{}", rust_function("sum")),
    );
    p.publish();
    assert_eq!(p.place("src/a.rs::sum"), "moved:T3 src/b.rs sum");
}

#[test]
fn a_rust_method_keeps_its_annotation_through_edits_and_a_rename() {
    let text = |name: &str, extra: &str| {
        format!(
            "pub struct S;\nimpl S {{\n    pub fn {name}(&self, items: &[u32]) -> u32 {{\n        let mut total = 0;\n        for item in items {{\n            total += item * 2 + 1;\n        }}\n        total{extra}\n    }}\n}}\n"
        )
    };
    let p = Project::annotated(
        &[("Cargo.toml", CARGO), ("src/lib.rs", &text("sum", ""))],
        &["src/lib.rs::S.sum"],
    );
    p.write("src/lib.rs", &text("sum", " + 1"));
    p.publish();
    assert_eq!(p.place("src/lib.rs::S.sum"), "matched src/lib.rs S/sum");
    p.write("src/lib.rs", &text("total_of", " + 1"));
    p.publish();
    assert_eq!(
        p.place("src/lib.rs::S.sum"),
        "moved:T5 src/lib.rs S/total_of"
    );
}

// ---- Notes ----

#[test]
fn an_edited_note_keeps_its_note_heading_and_block() {
    let p = Project::annotated(
        &[("a.md", &note("intro"))],
        &["a.md", "a.md#Top", "a.md#Top/Sub", "a.md^blk1"],
    );
    p.write("a.md", &note("a different intro"));
    let found = p.publish();
    assert_eq!(found.bind.as_ref().unwrap().minted, 0);
    assert_eq!(p.place("a.md"), "matched a.md a.md");
    assert_eq!(p.place("a.md#Top"), "matched a.md Top");
    assert_eq!(p.place("a.md#Top/Sub"), "matched a.md Top/Sub");
    assert_eq!(p.place("a.md^blk1"), "matched a.md ^blk1");
}

#[test]
fn a_renamed_note_with_the_same_text_keeps_everything() {
    let p = Project::annotated(
        &[("a.md", &note("intro"))],
        &["a.md", "a.md#Top/Sub", "a.md^blk1"],
    );
    p.remove("a.md");
    p.write("sub/b.md", &note("intro"));
    p.publish();
    assert_eq!(p.place("a.md"), "moved:M2 sub/b.md b.md");
    assert_eq!(p.place("a.md#Top/Sub"), "matched sub/b.md Top/Sub");
    assert_eq!(p.place("a.md^blk1"), "matched sub/b.md ^blk1");
}

#[test]
fn a_note_with_an_id_moves_to_a_folder_with_its_headings_and_blocks() {
    let p = Project::annotated(
        &[("a.md", &with_id(ID_1, &note("intro")))],
        &["a.md", "a.md#Top/Sub", "a.md^blk1"],
    );
    p.remove("a.md");
    p.write("folder/b.md", &with_id(ID_1, &note("rewritten")));
    p.publish();
    assert_eq!(p.place("a.md"), "matched folder/b.md b.md");
    assert_eq!(p.place("a.md#Top/Sub"), "matched folder/b.md Top/Sub");
    assert_eq!(p.place("a.md^blk1"), "matched folder/b.md ^blk1");
}

#[test]
fn a_renamed_and_edited_note_without_an_id_is_orphaned_but_its_unique_block_follows() {
    let p = Project::annotated(
        &[("a.md", &note("intro"))],
        &["a.md", "a.md#Top/Sub", "a.md^blk1"],
    );
    p.remove("a.md");
    p.write("b.md", &note("changed"));
    p.publish();
    assert_eq!(p.place("a.md"), "orphaned a.md a.md");
    assert_eq!(p.place("a.md#Top/Sub"), "orphaned a.md Top/Sub");
    assert_eq!(p.place("a.md^blk1"), "moved:M3 b.md ^blk1");
}

#[test]
fn a_note_that_turns_into_two_equal_files_is_ambiguous() {
    let p = Project::annotated(&[("a.md", "same text\n")], &["a.md"]);
    p.remove("a.md");
    p.write("b.md", "same text\n");
    p.write("c.md", "same text\n");
    p.publish();
    assert_eq!(p.place("a.md"), "ambiguous:M2 a.md a.md");
    assert_eq!(p.candidates("a.md"), ["path:b.md", "path:c.md"]);
}

#[test]
fn a_copied_note_leaves_the_annotation_on_the_original() {
    let p = Project::annotated(&[("a.md", "same text\n")], &["a.md"]);
    p.write("b.md", "same text\n");
    p.publish();
    assert_eq!(p.place("a.md"), "matched a.md a.md");
}

#[test]
fn an_added_id_binds_the_note_by_its_path_and_another_id_is_another_note() {
    let p = Project::annotated(&[("a.md", &note("intro"))], &["a.md"]);
    p.write("a.md", &with_id(ID_1, &note("intro")));
    p.publish();
    assert_eq!(p.place("a.md"), "moved:T2 a.md a.md");
    p.write("a.md", &with_id(ID_2, "something else\n"));
    p.publish();
    assert_eq!(p.place("a.md"), "orphaned a.md a.md");
}

#[test]
fn an_id_that_two_notes_carry_is_ignored() {
    let p = Project::annotated(
        &[
            ("a.md", &with_id(ID_1, "first\n")),
            ("b.md", &with_id(ID_1, "second\n")),
        ],
        &["a.md", "b.md"],
    );
    p.write("c.md", "more\n");
    p.publish();
    assert_eq!(p.place("a.md"), "matched a.md a.md");
    assert_eq!(p.place("b.md"), "matched b.md b.md");
}

#[test]
fn an_id_that_is_part_of_another_id_does_not_match_it() {
    let p = Project::annotated(&[("a.md", &with_id("note-1", "first\n"))], &["a.md"]);
    p.remove("a.md");
    p.write("b.md", &with_id("note-12", "second\n"));
    p.write("c.md", &with_id("a-note-1", "third\n"));
    p.publish();
    assert_eq!(p.place("a.md"), "orphaned a.md a.md");
}

#[test]
fn a_block_that_moves_with_its_text_follows_and_other_text_or_two_claims_are_ambiguous() {
    let start = || {
        Project::annotated(
            &[("a.md", "# A\n\ntext ^blk1\n"), ("b.md", "# B\n\nx\n")],
            &["a.md^blk1"],
        )
    };
    let p = start();
    p.write("a.md", "# A\n\ngone\n");
    p.write("b.md", "# B\n\nx ^blk1\n");
    p.publish();
    assert_eq!(p.place("a.md^blk1"), "ambiguous:M3 a.md ^blk1");
    assert_eq!(p.candidates("a.md^blk1").len(), 1);

    let p = start();
    p.write("a.md", "# A\n\ngone\n");
    p.write("b.md", "# B\n\nx\n\ntext ^blk1\n");
    p.publish();
    assert_eq!(p.place("a.md^blk1"), "moved:M3 b.md ^blk1");

    let p = start();
    p.write("a.md", "# A\n\ngone\n");
    p.write("b.md", "# B\n\nx ^blk1\n");
    p.write("c.md", "# C\n\ny ^blk1\n");
    p.publish();
    assert_eq!(p.place("a.md^blk1"), "ambiguous:M3 a.md ^blk1");
    assert_eq!(p.candidates("a.md^blk1").len(), 2);
}

#[test]
fn a_heading_that_moves_under_another_parent_follows_inside_its_note_only() {
    let start = || {
        Project::annotated(
            &[
                ("a.md", "# One\n\n## Item\n\nfoo\n\n# Two\n\nbar\n"),
                ("b.md", "# Other\n\nbaz\n"),
            ],
            &["a.md#One/Item"],
        )
    };
    let p = start();
    p.write(
        "a.md",
        "# One\n\nfoo\n\n# Two\n\nbar\n\n## Item\n\nchanged\n",
    );
    p.publish();
    assert_eq!(p.place("a.md#One/Item"), "ambiguous:M4 a.md One/Item");

    let p = start();
    p.write("a.md", "# One\n\n# Two\n\nbar\n\n## Item\n\nfoo\n");
    p.publish();
    assert_eq!(p.place("a.md#One/Item"), "moved:M4 a.md Two/Item");

    let p = start();
    p.write("a.md", "# One\n\nfoo\n\n# Two\n\nbar\n");
    p.write("b.md", "# Other\n\nbaz\n\n## Item\n\nfoo\n");
    p.publish();
    assert_eq!(p.place("a.md#One/Item"), "orphaned a.md One/Item");
}

#[test]
fn a_replaced_heading_never_takes_the_annotation() {
    for body in ["milk and eggs\n".to_owned(), format!("{LONG} milk\n")] {
        let p = Project::annotated(
            &[("n.md", &format!("# T\n\n## Salary negotiation\n\n{LONG}\n"))],
            &["n.md#T/Salary negotiation"],
        );
        p.write("n.md", &format!("# T\n\n## Grocery list\n\n{body}"));
        p.publish();
        assert_eq!(
            p.place("n.md#T/Salary negotiation"),
            "orphaned n.md T/Salary negotiation"
        );
    }
}

/// The text of the section shows that a renamed heading is the old one (tier M5). A short text does
/// not.
#[test]
fn a_renamed_heading_keeps_its_annotation() {
    for (body, place) in [
        (LONG, "moved:M5 a.md Top/New"),
        ("short text", "orphaned a.md Top/Old"),
    ] {
        let p = Project::annotated(
            &[("a.md", &format!("# Top\n\n## Old\n\n{body}\n"))],
            &["a.md#Top/Old"],
        );
        p.write("a.md", &format!("# Top\n\n## New\n\n{body}\n"));
        p.publish();
        assert_eq!(p.place("a.md#Top/Old"), place);
    }
}

fn items(texts: &[&str]) -> String {
    let mut out = "# Notes\n".to_owned();
    for text in texts {
        out.push_str(&format!("\n## Item\n\n{text}\n"));
    }
    out
}

/// Two equal headings, each with an annotation, then another list of sections.
fn duplicates(after: &[&str]) -> Project {
    let p = Project::new(&[("a.md", &items(&["alpha alpha", "beta beta"]))]);
    p.publish();
    let ids: Vec<String> = {
        let db = Connection::open(p.identity()).unwrap();
        let mut st = db
            .prepare("SELECT entity_id FROM locator WHERE name = 'Item' AND seq = 0 ORDER BY key")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    for (id, text) in ids.iter().zip(["alpha", "beta"]) {
        p.store().add(&p.ids, id, text, None, None).unwrap();
    }
    p.write("a.md", &items(after));
    p.publish();
    p
}

/// The ordinal of the heading that holds an annotation.
fn ordinal(p: &Project, text: &str) -> String {
    let store = p.store();
    let detail = store.detail(&entity_of(&store, text)).unwrap();
    detail
        .locator()
        .unwrap()
        .key
        .rsplit('#')
        .next()
        .unwrap()
        .to_owned()
}

/// The state and the ordinal of the annotations `alpha` and `beta` after the sections change.
fn after_change(after: &[&str]) -> [(String, String); 2] {
    let p = duplicates(after);
    ["alpha", "beta"].map(|text| {
        let state = p.place(text).split(' ').next().unwrap().to_owned();
        (state, ordinal(&p, text))
    })
}

fn states(expected: [(&str, &str); 2]) -> [(String, String); 2] {
    expected.map(|(state, at)| (state.to_owned(), at.to_owned()))
}

/// The content of the sections decides, not their places.
#[test]
fn equal_headings_follow_their_sections_and_wait_for_review_when_both_change() {
    for (after, expected) in [
        (
            &["beta beta", "alpha alpha"][..],
            [("moved:M5", "1"), ("moved:M5", "0")],
        ),
        (
            &["alpha alpha", "beta edited"],
            [("matched", "0"), ("matched", "1")],
        ),
        (
            &["beta beta", "alpha edited"],
            [("ambiguous:M5", "0"), ("moved:M5", "0")],
        ),
        (
            &["gamma gamma", "alpha alpha", "beta beta"],
            [("moved:M5", "1"), ("moved:M5", "2")],
        ),
        (&["beta beta"], [("orphaned", "0"), ("moved:M5", "0")]),
        (
            &["alpha edited", "beta edited"],
            [("ambiguous:M5", "0"), ("ambiguous:M5", "1")],
        ),
        (
            &["gamma gamma"],
            [("ambiguous:M5", "0"), ("ambiguous:M5", "1")],
        ),
    ] {
        assert_eq!(after_change(after), states(expected), "{after:?}");
    }
}

/// The section of an equal heading goes to a heading of another text. The annotation goes with it,
/// also when the other equal heading did not change.
#[test]
fn an_equal_heading_that_changes_places_with_another_one_keeps_its_annotation() {
    let long = |word: &str| format!("{word} ").repeat(12);
    let text = |second: &str, other: &str| {
        let (first, second, other) = (long("first"), long(second), long(other));
        format!("# Notes\n\n## Item\n\n{first}\n\n## Item\n\n{second}\n\n## Other\n\n{other}\n")
    };
    let p = Project::new(&[("a.md", &text("second", "other"))]);
    p.publish();
    let id = ordinal_entity(&p, "Item", 1);
    p.store().add(&p.ids, &id, "second", None, None).unwrap();
    // An edit in place stays.
    p.write("a.md", &text("edited", "other"));
    p.publish();
    assert_eq!(p.place("second"), "matched a.md Notes/Item");
    assert_eq!(ordinal(&p, "second"), "1");
    p.write("a.md", &text("other", "edited"));
    p.publish();
    assert_eq!(p.place("second"), "moved:M5 a.md Notes/Other");
}

// ---- A name is no evidence ----

/// The name is equal and the content is another one. The annotation stays, and the new place is a
/// candidate for review.
#[test]
fn an_equal_name_with_other_content_waits_for_review() {
    let main = |body: &str| format!("def main():\n    {body}\n");
    let config =
        |field: &str| format!("class Config:\n    def __init__(self):\n        self.{field} = 1\n");
    let todo = |at_taxes: &str, at_garden: &str| {
        format!("# Taxes\n\n{at_taxes}\n# Garden\n\nplants\n{at_garden}")
    };
    for (from, before, to, after, locator, place) in [
        (
            "tools/clean.py",
            main("delete_logs()"),
            "web/server.py",
            main("start(port=80)"),
            "tools/clean.py::main",
            "ambiguous:T3 tools/clean.py main",
        ),
        (
            "a.py",
            config("host"),
            "gui/theme.py",
            config("color"),
            "a.py::Config.__init__",
            "ambiguous:T3 a.py Config/__init__",
        ),
        (
            "a.md",
            todo("## TODO\n\nfile the return\n", ""),
            "a.md",
            todo("", "\n## TODO\n\nbuy seeds\n"),
            "a.md#Taxes/TODO",
            "ambiguous:M4 a.md Taxes/TODO",
        ),
        (
            "a.md",
            todo("## TODO\n\n", ""),
            "a.md",
            todo("", "\n## TODO\n"),
            "a.md#Taxes/TODO",
            "ambiguous:M4 a.md Taxes/TODO",
        ),
        (
            "ideas.md",
            String::new(),
            "shopping.md",
            String::new(),
            "ideas.md",
            "ambiguous:M2 ideas.md ideas.md",
        ),
    ] {
        let p = Project::annotated(&[(from, &before), ("k.py", "k = 1\n")], &[locator]);
        p.remove(from);
        p.write(to, &after);
        p.publish();
        assert_eq!(p.place(locator), place);
        assert_eq!(p.candidates(locator).len(), 1, "{locator}");
        // The next run keeps the review and its candidate.
        p.write("k.py", "k = 2\n");
        p.publish();
        assert_eq!(p.place(locator), place);
        assert_eq!(p.candidates(locator).len(), 1, "{locator}");
    }
}

#[test]
fn an_empty_file_does_not_take_the_annotation_of_another_one() {
    let p = Project::annotated(
        &[("billing/__init__.py", ""), ("k.py", "k = 1\n")],
        &["billing/__init__.py::"],
    );
    p.remove("billing/__init__.py");
    p.write("zoo/__init__.py", "");
    p.publish();
    let place = p.place("billing/__init__.py::");
    assert!(
        place.starts_with("ambiguous:T2f billing/__init__.py"),
        "{place}"
    );
}

/// `load` becomes `load_v1`. Later `load_v1` goes away and another function gets the name `load`.
#[test]
fn a_new_declaration_at_an_old_address_waits_for_review() {
    let p = Project::annotated(&[("a.py", &function("load"))], &["a.py::load"]);
    p.write("a.py", &function("load_v1"));
    p.publish();
    assert_eq!(p.place("a.py::load"), "moved:T5 a.py load_v1");
    let renamed = p.store();
    let id = entity_of(&renamed, "a.py::load");
    drop(renamed);
    p.store().accept(&id, None).unwrap();

    p.write("a.py", "def load(path):\n    return open(path).read()\n");
    p.publish();
    assert_eq!(p.place("a.py::load"), "ambiguous:T1h a.py load_v1");

    let key = p.candidates("a.py::load").remove(0);
    p.store().accept(&id, Some(&key)).unwrap();
    assert_eq!(p.place("a.py::load"), "matched a.py load");
}

/// The old content at the old address is the old function.
#[test]
fn a_rename_that_goes_back_finds_its_annotation() {
    let p = Project::annotated(&[("a.py", &function("load"))], &["a.py::load"]);
    p.write("a.py", &function("load_v1"));
    p.publish();
    p.write("a.py", &function("load"));
    p.publish();
    assert!(p.place("a.py::load").ends_with(" a.py load"));
}

#[test]
fn the_children_of_a_removed_note_keep_their_annotations() {
    let p = Project::annotated(
        &[("a.md", &note("x")), ("b.md", "# B\n")],
        &["a.md", "a.md#Top", "a.md^blk1", "b.md#B"],
    );
    p.remove("a.md");
    p.publish();
    assert_eq!(p.place("a.md"), "orphaned a.md a.md");
    assert_eq!(p.place("a.md#Top"), "orphaned a.md Top");
    assert_eq!(p.place("a.md^blk1"), "orphaned a.md ^blk1");
    assert_eq!(p.place("b.md#B"), "matched b.md B");
}

// ---- An address that another declaration takes ----

const OTHER: &str =
    "    import os\n    for name in sorted(q):\n        os.remove(name)\n    return None\n";

/// `alpha` with an unrelated body.
fn other_alpha() -> String {
    format!("def alpha(q):\n{OTHER}")
}

#[test]
fn a_new_declaration_never_takes_a_lost_annotation() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    p.write("a.py", "z = 1\n");
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha");
    p.write("a.py", &other_alpha());
    for _ in 0..2 {
        p.publish();
        assert_eq!(p.place("a.py::alpha"), "ambiguous:T1 a.py alpha");
        assert_eq!(p.candidates("a.py::alpha").len(), 1);
        // The locator names the declaration that is there now.
        assert_eq!(
            p.store().detail("a.py::alpha").unwrap().state(),
            BindOutcome::Matched
        );
        p.write("b.py", "y = 1\n");
    }
    p.write("a.py", &function("alpha"));
    p.publish();
    assert_eq!(
        p.store().list(&AnnotationFilter::default()).unwrap().len(),
        1
    );
    let id = entity_of(&p.store(), "a.py::alpha");
    let key = p.candidates("a.py::alpha").remove(0);
    p.store().accept(&id, Some(&key)).unwrap();
    assert_eq!(p.place("a.py::alpha"), "matched a.py alpha");
}

#[test]
fn a_rejected_rename_does_not_give_the_annotation_to_a_newcomer() {
    let p = Project::annotated(&[("a.py", &function("f"))], &["a.py::f"]);
    for name in ["g", "h"] {
        p.write("a.py", &function(name));
        p.publish();
    }
    let id = entity_of(&p.store(), "a.py::f");
    p.store().reject(&id).unwrap();
    p.write("a.py", &format!("{}\n\ndef g(q):\n{OTHER}", function("h")));
    p.publish();
    assert_eq!(p.place("a.py::f"), "ambiguous:T1 a.py g");
}

#[test]
fn functions_that_swap_names_or_files_keep_their_annotations() {
    let beta = other_alpha().replace("alpha", "beta");
    let p = Project::annotated(
        &[("a.py", &format!("{}\n\n{beta}", function("alpha")))],
        &["a.py::alpha", "a.py::beta"],
    );
    p.write(
        "a.py",
        &format!("{}\n\n{}", function("beta"), other_alpha()),
    );
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "moved:T5 a.py beta");
    assert_eq!(p.place("a.py::beta"), "moved:T5 a.py alpha");

    let (one, two) = (format!("# One\n\n{LONG}\n"), "# Two\n\nother text\n");
    let p = Project::annotated(
        &[("a.md", &one), ("b.md", two)],
        &["a.md", "b.md", "a.md#One"],
    );
    p.write("a.md", two);
    p.write("b.md", &one);
    p.publish();
    assert_eq!(p.place("a.md"), "moved:M2 b.md b.md");
    assert_eq!(p.place("b.md"), "moved:M2 a.md a.md");
    assert_eq!(p.place("a.md#One"), "matched b.md One");
}

#[test]
fn a_rename_over_a_deleted_function_does_not_take_its_annotation() {
    let p = Project::annotated(
        &[("a.py", &format!("{}\n\n{}", function("f"), other_alpha()))],
        &["a.py::f", "a.py::alpha"],
    );
    p.write("a.py", &function("alpha"));
    p.publish();
    assert_eq!(p.place("a.py::f"), "moved:T5 a.py alpha");
    assert!(
        p.place("a.py::alpha").starts_with("orphaned "),
        "{}",
        p.place("a.py::alpha")
    );
}

/// The function of `a.py` is edited, and becomes equal to one that another file loses.
#[test]
fn an_edit_that_makes_two_functions_equal_keeps_the_annotation() {
    let p = Project::annotated(
        &[("a.py", &function("alpha")), ("b.py", &other_alpha())],
        &["a.py::alpha", "b.py::alpha"],
    );
    p.write("a.py", &other_alpha());
    p.write("b.py", "z = 1\n");
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "matched a.py alpha");
    assert!(
        p.place("b.py::alpha").ends_with(" b.py alpha"),
        "{}",
        p.place("b.py::alpha")
    );
}

/// The old text has a new place, and other text has the old name. It can be a rename and a new
/// declaration, or a copy and an edit. Both places are candidates.
#[test]
fn text_that_leaves_its_name_to_other_text_waits_for_review() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    p.write(
        "a.py",
        &format!("{}\n\n{}", other_alpha(), function("beta")),
    );
    for _ in 0..2 {
        p.publish();
        assert_eq!(p.place("a.py::alpha"), "ambiguous:T1 a.py alpha");
        assert_eq!(p.candidates("a.py::alpha").len(), 2);
    }

    let long = |word: &str| format!("{word} ").repeat(12);
    let sections = |list: &[(&str, String)]| {
        let all: Vec<String> = list
            .iter()
            .map(|(h, t)| format!("## {h}\n\n{t}\n"))
            .collect();
        format!("# Doc\n\n{}", all.join("\n"))
    };
    let before = sections(&[("One", long("first")), ("Two", long("second"))]);
    let p = Project::annotated(&[("n.md", &before)], &["n.md#Doc/One", "n.md#Doc/Two"]);
    p.write(
        "n.md",
        &sections(&[
            ("Uno", long("first")),
            ("One", long("new")),
            ("Two", long("edited")),
        ]),
    );
    p.publish();
    assert_eq!(p.place("n.md#Doc/One"), "ambiguous:T1 n.md Doc/One");
    assert_eq!(p.candidates("n.md#Doc/One").len(), 2);
    assert_eq!(p.place("n.md#Doc/Two"), "matched n.md Doc/Two");

    // A text that is too short for a match by content, exchanged between two names.
    let short = |one: &str, two: &str| sections(&[("One", one.into()), ("Two", two.into())]);
    let p = Project::annotated(
        &[("n.md", &short("buy milk", "call home"))],
        &["n.md#Doc/One"],
    );
    p.write("n.md", &short("call home", "buy milk"));
    p.publish();
    assert_eq!(p.place("n.md#Doc/One"), "ambiguous:T1 n.md Doc/One");
    // One edit that makes a short text equal to another one is no exchange.
    let p = Project::annotated(
        &[("n.md", &short("buy milk", "call home"))],
        &["n.md#Doc/One"],
    );
    p.write("n.md", &short("call home", "call home"));
    p.publish();
    assert_eq!(p.place("n.md#Doc/One"), "matched n.md Doc/One");
}

#[test]
fn a_second_file_with_the_same_module_name_takes_nothing() {
    let p = Project::annotated(
        &[("pkg.py", &function("alpha"))],
        &["pkg.py::alpha", "pkg.py::alpha.x"],
    );
    p.write("pkg/__init__.py", &other_alpha());
    p.publish();
    // The package takes the name, so nothing reads `pkg.py`.
    assert_eq!(p.place("pkg.py::alpha"), "ambiguous:T1 pkg.py alpha");
    p.remove("pkg/__init__.py");
    p.publish();
    assert_eq!(p.place("pkg.py::alpha"), "matched pkg.py alpha");
    assert_eq!(p.place("pkg.py::alpha.x"), "matched pkg.py alpha/x");
}

#[test]
fn text_around_an_escape_is_part_of_the_content() {
    let print = |name: &str, text: &str| {
        format!("def {name}():\n    x = 1\n    print('{text}\\n', x, x, x, x, x)\n")
    };
    let p = Project::annotated(&[("a.py", &print("alpha", "red apples"))], &["a.py::alpha"]);
    p.write("a.py", &print("beta", "delete the database"));
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "orphaned a.py alpha");
}

#[test]
fn equal_headings_under_equal_parents_wait_for_review_when_the_parents_change_places() {
    let log = |first: &str, second: &str| {
        format!(
            "# Log\n\n## Meeting\n\n{first}\n\n### Actions\n\nnone\n\n## Meeting\n\n{second}\n\n### Actions\n\nnone\n"
        )
    };
    let p = Project::new(&[("m.md", &log("budget plan", "hiring plan"))]);
    p.publish();
    let first = ordinal_entity(&p, "Actions", 0);
    p.store()
        .add(&p.ids, &first, "actions", None, None)
        .unwrap();
    // An edit elsewhere in the note changes nothing.
    p.write(
        "m.md",
        &format!("{}\n## End\n\nmore\n", log("budget plan", "hiring plan")),
    );
    p.publish();
    assert_eq!(p.place("actions"), "matched m.md Log/Meeting/Actions");
    p.write("m.md", &log("hiring plan", "budget plan"));
    p.publish();
    assert_eq!(p.place("actions"), "ambiguous:M5 m.md Log/Meeting/Actions");
}

#[test]
fn a_new_equal_heading_at_another_place_takes_nothing() {
    let entries = |first: &str, second: &str| {
        format!("# Log\n\n## Entry\n\n{first}\n\n## Entry\n\n{second}\n")
    };
    let p = Project::new(&[("m.md", &entries("apples are red", "bananas are yellow"))]);
    p.publish();
    let first = ordinal_entity(&p, "Entry", 0);
    p.store().add(&p.ids, &first, "apples", None, None).unwrap();
    p.write("m.md", &entries("bananas are yellow", "tax forms are due"));
    p.publish();
    assert_eq!(p.place("apples"), "ambiguous:M5 m.md Log/Entry");
}

/// The id of the heading `name` with this ordinal.
fn ordinal_entity(p: &Project, name: &str, ordinal: u32) -> String {
    let db = Connection::open(p.identity()).unwrap();
    db.query_row(
        "SELECT entity_id FROM locator WHERE seq = 0 AND name = ?1 AND key LIKE ?2",
        [name.to_owned(), format!("%#{ordinal}")],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn the_parent_of_an_annotated_child_stays_after_many_runs() {
    let p = Project::annotated(
        &[("a.py", &function("alpha")), ("b.py", "z = 0\n")],
        &["a.py::alpha.x"],
    );
    p.write("a.py", "y = 1\n");
    for i in 0..105 {
        p.write("b.py", &format!("z = {i}\n"));
        p.publish();
    }
    p.write("a.py", &function("alpha"));
    p.publish();
    assert_eq!(p.place("a.py::alpha.x"), "matched a.py alpha/x");
}

#[test]
fn an_accepted_note_gets_its_headings_back_in_the_next_run() {
    let text = note(LONG);
    let p = Project::annotated(&[("a.md", &text)], &["a.md", "a.md#Top"]);
    p.remove("a.md");
    p.write("b.md", &text);
    p.write("c.md", &text);
    p.publish();
    let id = entity_of(&p.store(), "a.md");
    p.store().accept(&id, Some("path:b.md")).unwrap();
    p.publish();
    assert_eq!(p.place("a.md"), "matched b.md b.md");
    assert_eq!(p.place("a.md#Top"), "matched b.md Top");
}

// ---- A stop in the middle ----

/// Make a statement on the database fail.
fn trap(database: &Path, table: &str, condition: &str) {
    Connection::open(database)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TRIGGER trap BEFORE INSERT ON {table} WHEN {condition}
             BEGIN SELECT RAISE(ABORT, 'stopped here'); END;"
        ))
        .unwrap();
}

fn release(database: &Path) {
    Connection::open(database)
        .unwrap()
        .execute_batch("DROP TRIGGER trap;")
        .unwrap();
}

#[test]
fn a_stop_inside_the_bind_changes_nothing() {
    // In the middle of the code family, and at the very last write of the notes.
    for (table, condition) in [
        ("locator", "NEW.name = 'added'"),
        ("meta", "NEW.key = 'bound_input_digest'"),
    ] {
        let p = Project::annotated(
            &[("a.py", &function("alpha")), ("n.md", &note("intro"))],
            &["a.py::alpha", "n.md#Top"],
        );
        let rows = p.rows();
        p.remove("a.py");
        p.write(
            "b.py",
            &format!("{}\n{}", function("alpha"), function("added")),
        );
        p.write("n.md", &note("changed"));
        trap(p.identity(), table, condition);
        let stopped = p.try_publish();
        assert!(stopped.is_err(), "{table}: {stopped:?}");
        assert_eq!(p.rows(), rows, "{table}");
        release(p.identity());
        p.publish();
        // The file has a new function, so no hash pairs it: T3 binds.
        assert_eq!(p.place("a.py::alpha"), "moved:T3 b.py alpha");
        assert_eq!(p.place("n.md#Top"), "matched n.md Top");
    }
}

#[test]
fn a_stop_around_the_two_commits_loses_nothing() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    p.remove("a.py");
    p.write("b.py", &function("alpha"));
    // The facts do not write: the identity database stays as it was.
    let rows = p.rows();
    trap(&p.databases.facts, "revision", "1");
    assert!(p.try_publish().is_err());
    assert_eq!(p.rows(), rows);
    release(&p.databases.facts);
    // The facts write, and their commit fails.
    Connection::open(&p.databases.facts)
        .unwrap()
        .execute_batch(
            "CREATE TABLE child (id REFERENCES revision(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER trap AFTER INSERT ON revision BEGIN INSERT INTO child VALUES (99); END;",
        )
        .unwrap();
    assert!(p.try_publish().is_err());
    // The identity database committed first. The next publish binds nothing again.
    assert_eq!(p.place("a.py::alpha"), "moved:T2f b.py alpha");
    let rows = p.rows();
    release(&p.databases.facts);
    let again = p.publish();
    assert!(
        again.bind.as_ref().unwrap().skipped && !again.skipped,
        "{again:?}"
    );
    assert_eq!(p.rows(), rows);
}

#[test]
fn a_stop_while_the_root_is_replaced_leaves_the_store_with_its_root() {
    let p = Project::annotated(&[("a.py", &function("alpha"))], &["a.py::alpha"]);
    let rows = p.rows();
    let second = p.scratch.path().join("second");
    fs::create_dir(&second).unwrap();
    fs::write(second.join("a.py"), function("gamma")).unwrap();
    let mut databases = p.databases.clone();
    databases.replace_root_set = true;
    trap(p.identity(), "locator", "1");
    let indexed = Scippy::open(&second).index().unwrap();
    assert!(indexed.publish_with_ids(&databases, &p.ids).is_err());
    release(p.identity());
    assert_eq!(p.rows(), rows);
    p.publish();
    assert_eq!(p.place("a.py::alpha"), "matched a.py alpha");
}
