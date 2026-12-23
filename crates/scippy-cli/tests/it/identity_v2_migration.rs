//! The identity store migration from version 1 to version 2 (concept 10.3), through the binary.
//!
//! `tests/fixtures/identity_v1/` holds a version 1 store and its vault, made by scippy 0.6.1:
//! 20 entities (4 notes and 16 headings), 17 annotations, and no outcome or veto row.
//! `slash.md` is the R05 shape: `# A/B > ## C` has an entity, and `# A > ## B > ### C` has none.
//! The unit tests of `scippy-metalayer` cover the migration rules. These tests cover the first
//! publish after the migration, and the read commands.

use crate::common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::copy_tree;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/identity_v1")
}

/// The vault and a copy of the version 1 store, in a scratch folder.
struct Lab {
    _scratch: tempfile::TempDir,
    vault: PathBuf,
    db: PathBuf,
    identity: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let vault = scratch.path().join("vault");
        fs::create_dir(&vault).unwrap();
        copy_tree(&fixture().join("vault"), &vault);
        let identity = scratch.path().join("layer.identity.db");
        fs::copy(fixture().join("facts.identity.db"), &identity).unwrap();
        Self {
            vault,
            db: scratch.path().join("layer.sqlite"),
            identity,
            _scratch: scratch,
        }
    }

    /// Publish the vault. The vault moved since version 1 made the store, so the root set differs.
    fn index(&self) -> Value {
        let run = common::scippy()
            .args([
                "index",
                self.vault.to_str().unwrap(),
                "--output",
                self.db.with_extension("scip").to_str().unwrap(),
                "--metalayer",
                self.db.to_str().unwrap(),
                "--identity",
                self.identity.to_str().unwrap(),
                "--replace-root-set",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "index failed: {}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        serde_json::from_slice(&run.stdout).unwrap()
    }

    fn entity(&self, locator: &str) -> (i32, Value) {
        let run = common::scippy()
            .args([
                "metalayer",
                "entity",
                locator,
                "--identity",
                self.identity.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        let envelope = serde_json::from_slice(&run.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&run.stdout)));
        (run.status.code().unwrap(), envelope)
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let db =
            Connection::open_with_flags(&self.identity, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mut statement = db.prepare(sql).unwrap();
        let rows = statement.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }
}

const ENTITY_IDS: &str = "SELECT id FROM entity ORDER BY id";
const ANNOTATIONS: &str =
    "SELECT id || '|' || entity_id || '|' || body FROM annotation ORDER BY id";

#[test]
fn the_first_publish_after_the_migration_binds_every_heading_and_mints_the_two_missing_ones() {
    let lab = Lab::new();
    let old_ids = lab.rows(ENTITY_IDS);
    let old_annotations = lab.rows(ANNOTATIONS);
    assert_eq!((old_ids.len(), old_annotations.len()), (20, 17));

    let envelope = lab.index();
    let identity = &envelope["value"]["metalayer"]["identity"];
    // Every old entity binds. The migration mints two entities: `A > B > C` of `slash.md` (R05) and the literal heading `A~2` (R04).
    assert_eq!(identity["bound"], 20, "{identity}");
    assert_eq!(identity["minted"], 2, "{identity}");
    assert_eq!(identity["ambiguous"], 0, "{identity}");
    assert_eq!(identity["orphaned"], 0, "{identity}");

    // No entity moved, no outcome row exists, and each annotation is on its entity.
    let new_ids = lab.rows(ENTITY_IDS);
    assert_eq!(new_ids.len(), 22);
    let old: BTreeSet<&String> = old_ids.iter().collect();
    let new: BTreeSet<&String> = new_ids.iter().collect();
    assert!(old.is_subset(&new));
    assert!(lab.rows("SELECT entity_id FROM outcome").is_empty());
    assert_eq!(lab.rows(ANNOTATIONS), old_annotations);

    // Every old heading matched under T1: its current key is the version 2 key, and it has no
    // other key. An old key could only match by T1h, which leaves an outcome row.
    let stale =
        lab.rows("SELECT key FROM locator WHERE key NOT LIKE 'path:%' AND key NOT LIKE '%/h2:%'");
    assert!(stale.is_empty(), "{stale:?}");
}

#[test]
fn the_r05_headings_both_get_entities_and_both_answer_queries() {
    let lab = Lab::new();
    let before = lab
        .rows("SELECT entity_id FROM locator WHERE path = 'slash.md' AND name = 'C' AND seq = 0");
    assert_eq!(
        before.len(),
        1,
        "version 1 has one entity for the two `C` headings"
    );
    lab.index();
    let (code_a, a) = lab.entity("scippy loci vault . `slash.md`/C.");
    let (code_b, b) = lab.entity("scippy loci vault . `slash.md`/`C~2`.");
    assert_eq!((code_a, code_b), (0, 0), "{a}\n{b}");
    assert_eq!(a["ok"], true);
    assert_eq!(b["ok"], true);
    let (id_a, id_b) = (&a["value"]["id"], &b["value"]["id"]);
    assert_ne!(id_a, id_b);
    // The old entity keeps its id and its annotation. The new entity has the other container.
    assert_eq!(id_a, before[0].as_str());
    assert_eq!(
        a["value"]["locator"]["container"],
        serde_json::json!(["A/B"])
    );
    assert_eq!(
        b["value"]["locator"]["container"],
        serde_json::json!(["A", "B"])
    );
    assert_eq!(a["value"]["annotations"].as_array().unwrap().len(), 1);
    assert_eq!(a["value"]["outcome"]["state"], "matched");
    assert_eq!(b["value"]["outcome"]["state"], "matched");
}

#[test]
fn a_read_command_on_a_version_1_store_reports_the_schema_mismatch_and_keeps_the_store() {
    let lab = Lab::new();
    let before = fs::read(&lab.identity).unwrap();
    let (code, envelope) = lab.entity("scippy loci vault . `unique.md`/Alpha.");
    assert_eq!(code, 1, "{envelope}");
    assert_eq!(envelope["error"]["kind"], "identity-schema-mismatch");
    let message = envelope["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("format version 1") && message.contains("reads version 2"),
        "{message}"
    );
    assert!(message.contains("run a command that writes the store to migrate it"));
    assert_eq!(
        fs::read(&lab.identity).unwrap(),
        before,
        "the read wrote the store"
    );
    assert!(!lab.identity.with_extension("db.bak-v1").exists());
}
