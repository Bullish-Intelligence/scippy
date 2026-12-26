//! Run each publish of the rebinding tests on the engine of `scippy-store` too, and compare.
//!
//! Before a publish the identity store is copied. The old engine publishes into the original,
//! and the new engine binds the snapshot of the same result into the copy, with the same ids,
//! the same input digest, and the same previous files. All rows of both stores must be equal.
//! So a test that rejects, accepts, or annotates between two publishes reaches both engines.
//!
//! The new engine is stricter on purpose: a match by name goes to review when the content speaks
//! against it, and a review keeps its candidates. [`STRICTER`] lists the tests where that happens.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use scippy_core::AnalysisResult;
use scippy_store as new;

use crate::publish::{root_key, sha256_hex};
use crate::rebind::min_body_tokens;
use crate::{FixedIds, IdSource, Metalayer, PublishOptions, RebindReport};

/// The tests where the engines differ on purpose, and why.
const STRICTER: [(&str, &str); 4] = [
    (
        "rebind_tests::t3_binds_a_declaration_that_moves_to_another_file",
        "the declaration moves to another file and its body is another one",
    ),
    (
        "rebind_note_tests::a_heading_moves_under_another_parent_by_m4",
        "the heading is under another parent and its section is another one",
    ),
    (
        "rebind_note_tests::a_duplicate_group_of_the_same_size_binds_by_ordinal_after_an_edit",
        "two equal headings both have other content, so they can have changed places",
    ),
    (
        "rebind_note_tests::an_ambiguous_heading_whose_candidates_all_bind_stays_flagged",
        "a review keeps its candidates, and the old engine drops them in the next run",
    ),
];

/// The ids of the old run, to replay in the new run.
struct Recording<'a> {
    inner: &'a FixedIds,
    ids: RefCell<Vec<String>>,
}

impl IdSource for Recording<'_> {
    fn new_id(&self) -> String {
        let id = self.inner.new_id();
        self.ids.borrow_mut().push(id.clone());
        id
    }
    fn now(&self) -> String {
        self.inner.now()
    }
}

struct Replay {
    ids: RefCell<VecDeque<String>>,
    more: Cell<usize>,
    now: String,
}

impl new::IdSource for Replay {
    fn new_id(&self) -> String {
        let next = self.ids.borrow_mut().pop_front();
        // A stricter engine can mint more ids. The comparison of the rows sees each of them.
        next.unwrap_or_else(|| {
            self.more.set(self.more.get() + 1);
            format!("more-{}", self.more.get())
        })
    }
    fn now(&self) -> String {
        self.now.clone()
    }
}

/// The digest and the indexed files of the last facts revision.
fn previous(facts: &Path) -> Option<(String, BTreeMap<String, String>)> {
    let db = Connection::open(facts).unwrap();
    let digest: String = db
        .query_row(
            "SELECT input_digest FROM revision ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap()?;
    let mut st = db
        .prepare("SELECT path, sha256 FROM file WHERE status = 'indexed' AND sha256 IS NOT NULL")
        .unwrap();
    let files = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    Some((digest, files))
}

/// Every row of every table of an identity store.
fn rows(path: &Path) -> Vec<String> {
    let db = Connection::open(path).unwrap();
    let mut out = Vec::new();
    for (table, order) in [
        ("meta", "key"),
        ("entity", "id"),
        ("locator", "entity_id, seq"),
        ("outcome", "entity_id"),
        ("veto", "entity_id, key"),
        ("annotation", "id"),
    ] {
        let mut st = db
            .prepare(&format!("SELECT * FROM {table} ORDER BY {order}"))
            .unwrap();
        let columns = st.column_count();
        let mut found = st.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let values: Vec<String> = (0..columns)
                .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                .collect();
            out.push(format!("{table} {}", values.join(" | ")));
        }
    }
    out
}

/// The current key of each entity, its outcome, and its candidates.
fn states(path: &Path) -> BTreeMap<String, (String, String, String)> {
    let db = Connection::open(path).unwrap();
    let mut st = db
        .prepare(
            "SELECT l.entity_id, l.key, coalesce(o.outcome, 'matched'), coalesce(o.candidates, '')
             FROM locator l LEFT JOIN outcome o ON o.entity_id = l.entity_id WHERE l.seq = 0",
        )
        .unwrap();
    st.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Each entity that the engines treat in another way waits for review in the new store, and its
/// candidate is what the old engine bound it to. Return the number of these entities.
fn assert_only_stricter(known: &[String], old: &Path, new: &Path) -> usize {
    let (old, new) = (states(old), states(new));
    let mut stricter = 0;
    for id in known {
        let ((key, state, _), (_, now, candidates)) = (&old[id], &new[id]);
        if old[id] == new[id] {
            continue;
        }
        if state == "ambiguous" && now == "ambiguous" {
            assert!(!candidates.is_empty(), "{id} loses its candidates");
            stricter += 1;
            continue;
        }
        assert!(
            state == "matched" || state == "moved",
            "{id} is {state} in the old store"
        );
        assert_eq!(now, "ambiguous", "{id} binds in another way");
        assert!(
            candidates.contains(key.as_str()),
            "{id}: {key} not in {candidates}"
        );
        stricter += 1;
    }
    stricter
}

type Counts = (bool, Vec<(String, usize)>, usize, usize, usize, usize);

fn counts(r: &RebindReport) -> Counts {
    let bound: Vec<(String, usize)> = r.bound.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    (
        r.skipped,
        bound,
        r.minted,
        r.ambiguous,
        r.orphaned,
        r.collected,
    )
}

fn new_counts(r: &new::BindReport) -> Counts {
    let bound: Vec<(String, usize)> = r.bound.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    (
        r.skipped,
        bound,
        r.minted,
        r.ambiguous,
        r.orphaned,
        r.collected,
    )
}

/// Publish `result` with the old engine, check the new engine against it, and return the report.
pub(crate) fn publish(
    layer: &mut Metalayer,
    result: &AnalysisResult,
    facts: &Path,
    identity: &Path,
    ids: &FixedIds,
) -> RebindReport {
    let dir = tempfile::tempdir().unwrap();
    let mirror = dir.path().join("mirror.identity.db");
    if identity.exists() {
        Connection::open(identity)
            .unwrap()
            .execute("VACUUM INTO ?1", [mirror.to_str().unwrap()])
            .unwrap();
    }
    let before = previous(facts);
    let known: Vec<String> = if mirror.exists() {
        states(&mirror).into_keys().collect()
    } else {
        Vec::new()
    };
    let recording = Recording {
        inner: ids,
        ids: RefCell::default(),
    };
    let report = layer
        .publish_with_identity_ids(result, &PublishOptions::default(), identity, &recording)
        .unwrap()
        .rebind
        .expect("a rebind report");

    let mut store = new::IdentityStore::open(
        &mirror,
        &new::IdentityOptions::with_root_key(sha256_hex(result.project_root().as_bytes())),
    )
    .unwrap();
    assert_eq!(
        root_key(result),
        sha256_hex(result.project_root().as_bytes())
    );
    let digest: String = Connection::open(identity)
        .unwrap()
        .query_row(
            "SELECT value FROM meta WHERE key = 'bound_input_digest'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut options = new::BindOptions::new(digest);
    options.previous = before.map(|(input_digest, files)| new::PreviousFiles {
        input_digest,
        files,
    });
    options.min_body_tokens = min_body_tokens();
    let replay = Replay {
        ids: RefCell::new(recording.ids.into_inner().into()),
        more: Cell::new(0),
        now: ids.now(),
    };
    let found = store.bind(&result.snapshot(), &options, &replay).unwrap();
    drop(store);
    let (old_rows, new_rows) = (rows(identity), rows(&mirror));
    let thread = std::thread::current();
    let listed = STRICTER
        .iter()
        .find(|(test, _)| Some(*test) == thread.name());
    if let Some((test, why)) = listed
        && old_rows != new_rows
    {
        let stricter = assert_only_stricter(&known, identity, &mirror);
        assert!(stricter > 0, "{test}: nothing waits for review, but {why}");
        return report;
    }
    let only = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter().filter(|x| !b.contains(x)).cloned().collect()
    };
    assert!(
        old_rows == new_rows,
        "the stores differ.\nonly old: {:#?}\nonly new: {:#?}",
        only(&old_rows, &new_rows),
        only(&new_rows, &old_rows)
    );
    assert_eq!(counts(&report), new_counts(&found), "the reports differ");
    assert!(
        replay.ids.borrow().is_empty(),
        "the new engine mints fewer ids than the old one"
    );
    report
}
