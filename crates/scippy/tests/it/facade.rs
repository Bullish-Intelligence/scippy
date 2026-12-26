use std::fs;

use scippy::Scippy;
use scippy_model::Target;

#[test]
fn the_facade_indexes_a_fresh_project_and_returns_the_canonical_fact_set() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("pkg")).unwrap();
    fs::write(
        dir.path().join("pkg/lib.py"),
        "class Thing:\n    def run(self):\n        return 1\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("pkg/main.py"),
        "from pkg.lib import Thing\ndef use():\n    Thing().run()\n",
    )
    .unwrap();
    let indexed = Scippy::open(dir.path()).index().expect("index runs");
    let snapshot = indexed.snapshot();
    assert!(
        !snapshot.entities.is_empty(),
        "entities are in the snapshot"
    );
    assert!(
        snapshot
            .entities
            .iter()
            .any(|e| e.name == "Thing" && e.key.own.name == "Thing")
    );
    let main = snapshot
        .files
        .iter()
        .find(|f| f.path.as_str() == "pkg/main.py")
        .unwrap();
    assert!(
        main.references
            .iter()
            .any(|r| matches!(r.outcome.target(), Some(Target::Entity(_)))),
        "a cross-file reference is typed in the canonical fact set"
    );
    assert!(!indexed.scip_bytes().unwrap().is_empty());
    let mut store = scippy_store::FactsStore::open(dir.path().join("facts.db")).unwrap();
    let published = store
        .publish(snapshot, &scippy_store::PublishOptions::default())
        .unwrap();
    assert!(!published.skipped);
    let back = store.read().unwrap().expect("a stored revision");
    assert_eq!(&back.snapshot, snapshot);
    // The snapshot of a run is canonical.
    let mut canonical = snapshot.clone();
    canonical.canonicalize();
    assert_eq!(&canonical, snapshot);
}
