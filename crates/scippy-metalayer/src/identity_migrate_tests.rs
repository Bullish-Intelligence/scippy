//! Tests of the identity store migration from version 1 to version 2 (concept 10.3).
//!
//! The fixture is the version 1 store of step A of project 004, with its vault:
//! 20 entities, 20 locators, 17 annotations, and no veto or outcome row.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};

use rusqlite::Connection;

use crate::identity::{
    IdentityOptions, IdentityStore, MIGRATIONS, Migration, backup_path, split_container,
};
use crate::rebind::heading_suffix;
use crate::{AcceptAction, BindOutcome};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scippy-cli/tests/fixtures/identity_v1/facts.identity.db")
}

/// A copy of the version 1 fixture in a scratch folder.
fn v1_copy() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.identity.db");
    std::fs::copy(fixture(), &path).unwrap();
    (dir, path)
}

fn open(path: &Path) -> IdentityStore {
    IdentityStore::open(path, &IdentityOptions::default()).unwrap()
}

/// Every row of every table, as text, in a fixed order.
fn dump(path: &Path) -> Vec<String> {
    let db = Connection::open(path).unwrap();
    let mut out = Vec::new();
    for (table, order) in [
        ("entity", "id"),
        ("locator", "entity_id, seq"),
        ("outcome", "entity_id"),
        ("veto", "entity_id, key"),
        ("annotation", "id"),
        ("meta", "key"),
    ] {
        let mut statement = db
            .prepare(&format!("SELECT * FROM {table} ORDER BY {order}"))
            .unwrap();
        let width = statement.column_count();
        let rows = statement
            .query_map([], |r| {
                let mut cells = Vec::new();
                for i in 0..width {
                    let cell: rusqlite::types::Value = r.get(i)?;
                    cells.push(format!("{cell:?}"));
                }
                Ok(format!("{table}: {}", cells.join(" | ")))
            })
            .unwrap();
        out.extend(rows.map(Result::unwrap));
    }
    let version: i32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    out.push(format!("user_version {version}"));
    out
}

fn query<T: rusqlite::types::FromSql>(path: &Path, sql: &str) -> Vec<T> {
    let db = Connection::open(path).unwrap();
    let mut statement = db.prepare(sql).unwrap();
    let rows = statement.query_map([], |r| r.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// The entity id of the heading with this name and container (`/` between ancestors).
fn heading(path: &Path, name: &str, container: &str) -> String {
    let container = container.to_owned();
    let ids: Vec<String> = query(
        path,
        &format!(
            "SELECT e.id FROM entity e JOIN locator l ON l.entity_id = e.id AND l.seq = 0
             WHERE e.kind = 'heading' AND l.name = '{}' AND l.container = '{container}'",
            name.replace('\'', "''")
        ),
    );
    assert_eq!(ids.len(), 1, "{name} in {container}: {ids:?}");
    ids[0].clone()
}

fn key_of(path: &Path, id: &str) -> String {
    query::<String>(
        path,
        &format!("SELECT key FROM locator WHERE entity_id = '{id}' AND seq = 0"),
    )
    .remove(0)
}

fn v2_key(note: &str, ancestors: &[&str], text: &str, ordinal: u32) -> String {
    let ancestors: Vec<String> = ancestors.iter().map(|a| (*a).to_owned()).collect();
    format!("{note}/{}", heading_suffix(&ancestors, text, ordinal))
}

fn parent_of(path: &Path, id: &str) -> String {
    query::<String>(
        path,
        &format!("SELECT parent_id FROM entity WHERE id = '{id}'"),
    )
    .remove(0)
}

fn execute(path: &Path, sql: &str) {
    Connection::open(path).unwrap().execute_batch(sql).unwrap();
}

#[test]
fn the_migration_rewrites_each_heading_locator_and_keeps_the_rest() {
    let (_dir, path) = v1_copy();
    let before = dump(&path);
    assert!(before.contains(&"user_version 1".to_owned()));
    let _ = open(&path);
    let after = dump(&path);
    assert!(after.contains(&"user_version 2".to_owned()));

    // Entities, annotations, and outcomes do not change. No row appears or goes.
    for table in ["entity", "annotation", "outcome", "veto", "meta"] {
        let prefix = format!("{table}: ");
        let pick = |rows: &[String]| -> Vec<String> {
            rows.iter()
                .filter(|r| r.starts_with(&prefix))
                .cloned()
                .collect()
        };
        assert_eq!(pick(&before), pick(&after), "table {table}");
    }
    assert_eq!(before.len(), after.len());

    // Each heading key is the version 2 encoding of its container, name, and ordinal.
    let db = Connection::open(&path).unwrap();
    let mut statement = db
        .prepare(
            "SELECT e.parent_id, l.key, l.name, l.container FROM locator l
             JOIN entity e ON e.id = l.entity_id WHERE e.kind = 'heading'",
        )
        .unwrap();
    let rows: Vec<(String, String, String, String)> = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 16);
    for (note, key, name, container) in rows {
        let (_, ordinal) = key.rsplit_once('#').unwrap();
        let ancestors = split_container(&container);
        let ancestors: Vec<&str> = ancestors.iter().map(AsRef::as_ref).collect();
        assert_eq!(
            key,
            v2_key(&note, &ancestors, &name, ordinal.parse().unwrap())
        );
    }
}

#[test]
fn the_backup_of_version_1_holds_the_original_rows() {
    let (_dir, path) = v1_copy();
    let before = dump(&path);
    let _ = open(&path);
    // The open turns the WAL mode on before it copies, so the bytes of the header differ.
    assert_eq!(dump(&backup_path(&path, 1)), before);
}

#[test]
fn the_r05_headings_get_different_keys() {
    let (_dir, path) = v1_copy();
    let slash = heading(&path, "C", "A/B");
    let note = parent_of(&path, &slash);
    assert_eq!(key_of(&path, &slash), format!("{note}/A/B/C#0"));
    let _ = open(&path);
    assert_eq!(key_of(&path, &slash), v2_key(&note, &["A/B"], "C", 0));
    assert_ne!(key_of(&path, &slash), v2_key(&note, &["A", "B"], "C", 0));
}

#[test]
fn a_second_open_does_not_migrate_again() {
    let (_dir, path) = v1_copy();
    let _ = open(&path);
    let once = dump(&path);
    let backup = std::fs::read(backup_path(&path, 1)).unwrap();
    let store = open(&path);
    assert_eq!(store.version(), 2);
    drop(store);
    // A second run over the new keys would find them unparseable and record outcomes.
    assert_eq!(dump(&path), once);
    assert_eq!(std::fs::read(backup_path(&path, 1)).unwrap(), backup);
    assert!(!backup_path(&path, 2).exists());
}

#[test]
fn an_interrupted_migration_leaves_the_version_1_store_and_its_backup() {
    let (_dir, path) = v1_copy();
    let before = dump(&path);
    fn fail(_: &rusqlite::Transaction<'_>) -> Result<(), scippy_core::ScippyError> {
        Err(scippy_core::ScippyError::Storage("interrupted".into()))
    }
    // The real step runs first. The next step fails. The transaction must undo the real step.
    let steps: &[Migration] = &[MIGRATIONS[0], MIGRATIONS[1], fail];
    let result = IdentityStore::open_with(&path, &IdentityOptions::default(), 3, steps);
    assert!(result.is_err());
    assert_eq!(dump(&path), before);
    assert_eq!(dump(&backup_path(&path, 1)), before);
    // A later open migrates as usual.
    let _ = open(&path);
    assert!(dump(&path).contains(&"user_version 2".to_owned()));
}

#[test]
fn a_version_3_store_is_refused_and_left_as_it_was() {
    let (_dir, path) = v1_copy();
    execute(&path, "PRAGMA user_version = 3");
    let before = dump(&path);
    let error = IdentityStore::open(&path, &IdentityOptions::default()).unwrap_err();
    assert!(error.to_string().contains("version 3"), "{error}");
    assert!(error.to_string().contains("reads version 2"), "{error}");
    assert!(IdentityStore::open_read_only(&path).is_err());
    assert_eq!(dump(&path), before);
    assert!(!backup_path(&path, 3).exists());
}

#[test]
fn a_read_of_a_version_1_store_does_not_migrate() {
    let (_dir, path) = v1_copy();
    let before = dump(&path);
    let error = IdentityStore::open_read_only(&path).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("run a command that writes the store"),
        "{error}"
    );
    assert_eq!(dump(&path), before);
    assert!(!backup_path(&path, 1).exists());
}

#[test]
fn an_unparseable_row_keeps_its_key_and_annotation_and_gets_an_ambiguous_outcome() {
    let (_dir, path) = v1_copy();
    let id = heading(&path, "Delta", "Alpha");
    execute(
        &path,
        &format!("UPDATE locator SET key = 'not a locator' WHERE entity_id = '{id}'"),
    );
    let notes_before: Vec<String> = query(
        &path,
        &format!("SELECT id || body FROM annotation WHERE entity_id = '{id}'"),
    );
    assert_eq!(notes_before.len(), 1);
    let _ = open(&path);
    assert_eq!(key_of(&path, &id), "not a locator");
    let notes_after: Vec<String> = query(
        &path,
        &format!("SELECT id || body FROM annotation WHERE entity_id = '{id}'"),
    );
    assert_eq!(notes_after, notes_before);
    let outcomes: Vec<String> = query(
        &path,
        "SELECT entity_id || ' ' || outcome FROM outcome ORDER BY entity_id",
    );
    assert_eq!(outcomes, [format!("{id} ambiguous")]);
}

#[test]
fn a_veto_follows_the_locator_row_with_its_old_key() {
    let (_dir, path) = v1_copy();
    let slash = heading(&path, "C", "A/B");
    let note = parent_of(&path, &slash);
    let other = heading(&path, "Delta", "Alpha");
    execute(
        &path,
        &format!("INSERT INTO veto VALUES ('{other}', '{note}/A/B/C#0')"),
    );
    let _ = open(&path);
    let vetoes: Vec<String> = query(&path, "SELECT key FROM veto");
    assert_eq!(vetoes, [v2_key(&note, &["A/B"], "C", 0)]);
}

#[test]
fn a_veto_without_a_row_gets_a_veto_for_each_component_split() {
    let (_dir, path) = v1_copy();
    let slash = heading(&path, "C", "A/B");
    let note = parent_of(&path, &slash);
    let other = heading(&path, "Delta", "Alpha");
    // No locator row has this old key: no heading `X` has the ancestors `A/B`.
    execute(
        &path,
        &format!(
            "INSERT INTO veto VALUES ('{other}', '{note}/A/B/X#0'), ('{other}', '{note}//Q#0')"
        ),
    );
    let _ = open(&path);
    let vetoes: BTreeSet<String> = query::<String>(&path, "SELECT key FROM veto")
        .into_iter()
        .collect();
    let want: BTreeSet<String> = [
        // A / B/X and A/B / X and A / B / X.
        v2_key(&note, &["A"], "B/X", 0),
        v2_key(&note, &["A/B"], "X", 0),
        v2_key(&note, &["A", "B"], "X", 0),
        // The root heading `Q`, and the same text under one empty ancestor.
        v2_key(&note, &[], "Q", 0),
        v2_key(&note, &[""], "Q", 0),
    ]
    .into_iter()
    .collect();
    assert_eq!(vetoes, want);
}

#[test]
fn a_veto_that_cannot_be_split_stays_and_flags_its_entity() {
    let (_dir, path) = v1_copy();
    let other = heading(&path, "Delta", "Alpha");
    execute(
        &path,
        &format!("INSERT INTO veto VALUES ('{other}', 'no ordinal here')"),
    );
    let _ = open(&path);
    let vetoes: Vec<String> = query(&path, "SELECT key FROM veto");
    assert_eq!(vetoes, ["no ordinal here"]);
    let outcomes: Vec<String> = query(&path, "SELECT entity_id || ' ' || outcome FROM outcome");
    assert_eq!(outcomes, [format!("{other} ambiguous")]);
}

/// A locator is a function of the component sequence. Different sequences give different keys.
#[test]
fn different_component_sequences_give_different_locators() {
    // Texts that fake a boundary or a length: `/`, `:`, `#`, digits, the marker, and non-ASCII.
    let atoms = [
        "", "a", "/", "a/b", ":", "1:a", "#", "0", "h2:", "é", "a#0", "2:ab",
    ];
    let mut sequences: Vec<Vec<String>> = vec![Vec::new()];
    let mut frontier = sequences.clone();
    for _ in 0..3 {
        let mut next = Vec::new();
        for seq in &frontier {
            for atom in atoms {
                let mut longer = seq.clone();
                longer.push(atom.to_owned());
                next.push(longer);
            }
        }
        sequences.extend(next.iter().cloned());
        frontier = next;
    }
    let mut seen: std::collections::HashMap<String, (Vec<String>, u32)> = Default::default();
    for seq in sequences.iter().filter(|s| !s.is_empty()) {
        let (text, ancestors) = seq.split_last().unwrap();
        for ordinal in [0_u32, 1, 12] {
            let key = heading_suffix(ancestors, text, ordinal);
            let (_, last) = key.rsplit_once('#').unwrap();
            assert_eq!(
                last,
                ordinal.to_string(),
                "the ordinal is the last `#` segment"
            );
            let value = (seq.clone(), ordinal);
            if let Some(old) = seen.insert(key.clone(), value.clone()) {
                panic!("{old:?} and {value:?} share the locator {key:?}");
            }
        }
    }
    assert!(seen.len() > 5000);
}

#[test]
fn the_locator_encoding_is_the_one_of_concept_10_2() {
    let strings = |parts: &[&str]| parts.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
    assert_eq!(heading_suffix(&[], "C", 0), "h2:0:1:C#0");
    assert_eq!(
        heading_suffix(&strings(&["A", "B"]), "C", 1),
        "h2:2:1:A1:B1:C#1"
    );
    assert_eq!(
        heading_suffix(&strings(&["A/B"]), "C", 0),
        "h2:1:3:A/B1:C#0"
    );
    // The length counts bytes.
    assert_eq!(heading_suffix(&[], "é", 0), "h2:0:2:é#0");
}

/// A version 1 copy where `Other > Item` of `repeat.md` is `ambiguous` between the first two
/// `Item` headings of `Repeat`. The candidates hold the version 1 keys of those headings, as
/// scippy 0.6.1 wrote them. The candidates have no annotation, so `accept` can bind them.
/// The result is the path, the ambiguous entity, and the two candidate entities.
fn ambiguous_v1() -> (tempfile::TempDir, PathBuf, String, [String; 2]) {
    let (dir, path) = v1_copy();
    let ambiguous = heading(&path, "Item", "Other");
    let first = query::<String>(
        &path,
        "SELECT e.id FROM entity e JOIN locator l ON l.entity_id = e.id
         WHERE l.container = 'Repeat' AND l.name = 'Item' AND l.key LIKE '%#0'",
    )
    .remove(0);
    let second = query::<String>(
        &path,
        "SELECT e.id FROM entity e JOIN locator l ON l.entity_id = e.id
         WHERE l.container = 'Repeat' AND l.name = 'Item' AND l.key LIKE '%#1'",
    )
    .remove(0);
    let candidates = serde_json::to_string(&[key_of(&path, &first), key_of(&path, &second)])
        .unwrap()
        .replace('\'', "''");
    execute(
        &path,
        &format!(
            "INSERT INTO outcome (entity_id, outcome, tier, candidates, since_digest)
             VALUES ('{ambiguous}', 'ambiguous', 'M5', '{candidates}', 'old');
             DELETE FROM annotation WHERE entity_id IN ('{first}', '{second}');"
        ),
    );
    (dir, path, ambiguous, [first, second])
}

fn candidates_of(path: &Path, id: &str) -> Vec<String> {
    let text = query::<String>(
        path,
        &format!("SELECT candidates FROM outcome WHERE entity_id = '{id}'"),
    )
    .remove(0);
    serde_json::from_str(&text).unwrap()
}

#[test]
fn the_migration_rewrites_the_candidates_of_an_ambiguous_heading() {
    let (_dir, path, ambiguous, [first, second]) = ambiguous_v1();
    let note = parent_of(&path, &first);
    let _ = open(&path);
    // The candidates are the version 2 keys that the locators of the two headings now hold. The
    // outcome stays `ambiguous`.
    let mut expected = vec![key_of(&path, &first), key_of(&path, &second)];
    expected.sort();
    assert_eq!(
        expected,
        [
            v2_key(&note, &["Repeat"], "Item", 0),
            v2_key(&note, &["Repeat"], "Item", 1)
        ]
    );
    assert_eq!(candidates_of(&path, &ambiguous), expected);
    let outcome: Vec<String> = query(
        &path,
        &format!("SELECT outcome FROM outcome WHERE entity_id = '{ambiguous}'"),
    );
    assert_eq!(outcome, ["ambiguous"]);
}

#[test]
fn a_candidate_that_no_locator_translates_keeps_its_key_and_the_outcome_stays_ambiguous() {
    let (_dir, path, ambiguous, [first, _]) = ambiguous_v1();
    let note = parent_of(&path, &first);
    let stray = format!("{note}/Repeat/Missing#0");
    execute(
        &path,
        &format!(
            "UPDATE outcome SET candidates = json_insert(candidates, '$[#]', '{stray}')
             WHERE entity_id = '{ambiguous}'"
        ),
    );
    let _ = open(&path);
    let found = candidates_of(&path, &ambiguous);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(found.contains(&stray));
    assert!(found.contains(&v2_key(&note, &["Repeat"], "Item", 0)));
}

#[test]
fn accept_with_a_version_2_candidate_key_binds_it() {
    let (_dir, path, ambiguous, [first, _]) = ambiguous_v1();
    let note = parent_of(&path, &first);
    let mut store = open(&path);
    let key = v2_key(&note, &["Repeat"], "Item", 0);
    let old = v2_key(&note, &["Other"], "Item", 0);
    let result = store.accept(&ambiguous, Some(&key)).unwrap();
    assert_eq!(result.entity_id, ambiguous);
    drop(store);
    // The entity takes the locator of the candidate, and the outcome is gone.
    assert_eq!(key_of(&path, &ambiguous), key);
    assert_ne!(key, old);
    assert!(candidates_gone(&path, &ambiguous));
}

fn candidates_gone(path: &Path, id: &str) -> bool {
    query::<String>(
        path,
        &format!("SELECT entity_id FROM outcome WHERE entity_id = '{id}'"),
    )
    .is_empty()
}

#[test]
fn reject_of_a_migrated_ambiguous_entity_writes_version_2_vetoes() {
    let (_dir, path, ambiguous, [first, second]) = ambiguous_v1();
    let note = parent_of(&path, &first);
    let mut store = open(&path);
    let vetoed = store.reject(&ambiguous).unwrap();
    drop(store);
    let expected = vec![
        v2_key(&note, &["Repeat"], "Item", 0),
        v2_key(&note, &["Repeat"], "Item", 1),
    ];
    let mut vetoed_sorted = vetoed;
    vetoed_sorted.sort();
    assert_eq!(vetoed_sorted, expected);
    let mut rows: Vec<String> = query(
        &path,
        &format!("SELECT key FROM veto WHERE entity_id = '{ambiguous}'"),
    );
    rows.sort();
    assert_eq!(rows, expected);
    let _ = second;
}

/// The three rules that the migration holds as its own copy. The text is the rule of version 2
/// as it was released. A change of the live rule must not change this step.
#[test]
fn the_migration_writes_the_frozen_version_2_keys() {
    let (_dir, path) = v1_copy();
    let slash = heading(&path, "C", "A/B");
    let plain = heading(&path, "Delta", "Alpha");
    let note = parent_of(&path, &slash);
    let _ = open(&path);
    assert_eq!(key_of(&path, &slash), format!("{note}/h2:1:3:A/B1:C#0"));
    assert_eq!(
        key_of(&path, &plain),
        format!("{}/h2:1:5:Alpha5:Delta#0", parent_of(&path, &plain))
    );
}

/// A version 1 container is a plain join by U+001F, also when a name holds the live escape.
#[test]
fn the_migration_reads_a_version_1_container_without_the_live_escape() {
    let (_dir, path) = v1_copy();
    let id = heading(&path, "Delta", "Alpha");
    let note = parent_of(&path, &id);
    // Version 1 wrote the name `x<U+001E>y` as it was. Its key joined the names with `/`.
    execute(
        &path,
        &format!(
            "UPDATE locator SET container = 'x\u{1e}y', key = '{note}/x\u{1e}y/Delta#0'
             WHERE entity_id = '{id}'"
        ),
    );
    let _ = open(&path);
    let want = format!("{note}/h2:1:3:x\u{1e}y5:Delta#0");
    assert_eq!(key_of(&path, &id), want);
}

fn outcome_of(path: &Path, id: &str) -> Vec<String> {
    query(
        path,
        &format!(
            "SELECT outcome || ' ' || ifnull(tier, '-') || ' ' || ifnull(candidates, '-')
             FROM outcome WHERE entity_id = '{id}'"
        ),
    )
}

/// Four entities with a veto that the migration cannot split: more than 12 `/` in the key.
#[test]
fn a_veto_with_too_many_slashes_stays_and_its_flag_is_not_dropped() {
    let (_dir, path) = v1_copy();
    let ids: Vec<String> = query(
        &path,
        "SELECT id FROM entity WHERE kind = 'heading' ORDER BY id LIMIT 4",
    );
    let [orphan, ambiguous, moved, none] = [&ids[0], &ids[1], &ids[2], &ids[3]];
    let long = "n/a/b/c/d/e/f/g/h/i/j/k/l/m/n#0";
    assert_eq!(long.matches('/').count(), 14);
    let mut sql = String::new();
    for id in [orphan, ambiguous, moved, none] {
        sql += &format!("INSERT INTO veto VALUES ('{id}', '{long}');");
    }
    sql += &format!(
        "INSERT INTO outcome VALUES ('{orphan}', 'orphaned', NULL, NULL, 'old');
         INSERT INTO outcome VALUES ('{ambiguous}', 'ambiguous', 'M5', '[\"k1\",\"k2\"]', 'old');
         INSERT INTO outcome VALUES ('{moved}', 'moved', 'T3', NULL, 'old');"
    );
    execute(&path, &sql);
    let _ = open(&path);
    // Each veto stays as it was: no later step can match it.
    let vetoes: Vec<String> = query(&path, "SELECT key FROM veto");
    assert_eq!(vetoes, [long; 4]);
    // An orphan and an entity with no outcome now show the flag. An ambiguous entity keeps its
    // candidates, and a moved entity keeps its tier.
    assert_eq!(outcome_of(&path, orphan), ["ambiguous - -"]);
    assert_eq!(outcome_of(&path, none), ["ambiguous - -"]);
    assert!(outcome_of(&path, ambiguous)[0].starts_with("ambiguous M5 "));
    assert_eq!(outcome_of(&path, moved), ["moved T3 -"]);
}

#[test]
fn a_veto_with_the_most_slashes_gets_each_split() {
    let (_dir, path) = v1_copy();
    let other = heading(&path, "Delta", "Alpha");
    // The part after the note id has 12 `/`: the limit.
    let old = "n/a/b/c/d/e/f/g/h/i/j/k/l/m#0";
    assert_eq!(old.matches('/').count(), 13);
    execute(
        &path,
        &format!("INSERT INTO veto VALUES ('{other}', '{old}')"),
    );
    let _ = open(&path);
    // Each choice of boundaries among the 12 `/` that has at least one boundary.
    let vetoes: Vec<String> = query(&path, "SELECT key FROM veto");
    assert_eq!(vetoes.len(), (1 << 12) - 1);
    assert!(outcome_of(&path, &other).is_empty());
}

/// An untranslated key leaves an `ambiguous` entity with no candidate. `accept` ends the review.
#[test]
fn accept_clears_the_flag_of_an_unparseable_row() {
    let (_dir, path) = v1_copy();
    let id = heading(&path, "Delta", "Alpha");
    execute(
        &path,
        &format!("UPDATE locator SET key = 'not a locator' WHERE entity_id = '{id}'"),
    );
    let mut store = open(&path);
    assert_eq!(outcome_of(&path, &id), ["ambiguous - -"]);
    let error = store.accept(&id, Some("k")).unwrap_err();
    assert_eq!(error.kind(), "bad-argument");
    let done = store.accept(&id, None).unwrap();
    assert_eq!(done.action, AcceptAction::Cleared);
    drop(store);
    assert!(outcome_of(&path, &id).is_empty());
    assert_eq!(key_of(&path, &id), "not a locator");
}

#[test]
fn reject_of_the_flag_of_an_unparseable_row_orphans_the_entity() {
    let (_dir, path) = v1_copy();
    let id = heading(&path, "Delta", "Alpha");
    execute(
        &path,
        &format!("UPDATE locator SET key = 'not a locator' WHERE entity_id = '{id}'"),
    );
    let mut store = open(&path);
    assert_eq!(store.reject(&id).unwrap(), Vec::<String>::new());
    assert_eq!(
        store.get_outcome(&id).unwrap().unwrap().outcome,
        BindOutcome::Orphaned
    );
}

/// Opens that race on a version 1 store: each one can see version 1 before the first one takes
/// the lock. No open may replace the backup with a migrated copy.
#[test]
fn concurrent_opens_keep_the_version_1_backup() {
    for _ in 0..4 {
        let (_dir, path) = v1_copy();
        let before = dump(&path);
        let start = Arc::new(Barrier::new(6));
        let opens: Vec<_> = (0..6)
            .map(|_| {
                let (path, start) = (path.clone(), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    IdentityStore::open(&path, &IdentityOptions::default()).map(drop)
                })
            })
            .collect();
        for open in opens {
            open.join().unwrap().unwrap();
        }
        assert_eq!(dump(&backup_path(&path, 1)), before);
        assert!(dump(&path).contains(&"user_version 2".to_owned()));
    }
}

/// A store that is migrated already has nothing to back up. An open of it leaves the backup.
#[test]
fn an_open_of_a_migrated_store_leaves_the_backup_alone() {
    let (_dir, path) = v1_copy();
    let _ = open(&path);
    std::fs::write(backup_path(&path, 1), b"the only backup").unwrap();
    let _ = open(&path);
    assert_eq!(
        std::fs::read(backup_path(&path, 1)).unwrap(),
        b"the only backup"
    );
}

/// The backup is written under the lock: an open that waits for the lock does not copy a file
/// before it has the lock. A writer that holds the lock changes the version, and the open then
/// makes no backup at all.
#[test]
fn an_open_that_waits_for_the_lock_backs_up_the_state_after_the_wait() {
    let (_dir, path) = v1_copy();
    // In WAL mode, the open reads the header before it takes the lock.
    execute(&path, "PRAGMA journal_mode=WAL");
    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let waiting = {
        let path = path.clone();
        std::thread::spawn(move || {
            IdentityStore::open(&path, &IdentityOptions::default()).map(drop)
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    // While the open waits, the holder marks the store as already migrated.
    holder
        .execute_batch("PRAGMA user_version = 2; COMMIT")
        .unwrap();
    waiting.join().unwrap().unwrap();
    assert!(!backup_path(&path, 1).exists());
}
