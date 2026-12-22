use std::fs;
use std::path::PathBuf;

use scippy_model::{
    BaseKind, Code, Digests, Entity, EntityId, EntityKey, EntityOriginKey, FactSpan, FileFacts,
    FileStatus, KeyPart, Kind, RunInfo, Site, Snapshot,
};
use scippy_store::{
    AnnotationFilter, BindOutcome, FactsStore, FixedIds, IdentityOptions, IdentityStore,
};

fn file(path: &str, text: &str, sites: Vec<Site>) -> FileFacts {
    FileFacts {
        path: scippy_model::ProjectRelativePath::new(path).unwrap(),
        pack: Some("python".into()),
        status: FileStatus::Indexed {
            repaired: false,
            partial: false,
        },
        sha256: None,
        source: Some(text.into()),
        stale: false,
        references: Vec::new(),
        sites,
    }
}

fn code_key(name: &str) -> EntityKey {
    EntityKey {
        origin: EntityOriginKey {
            pack: "python".into(),
            root: String::new(),
            package: None,
        },
        parents: Vec::new(),
        own: KeyPart::new("term", name),
    }
}

fn code_entity(name: &str, body: Option<&str>) -> Entity {
    Entity {
        key: code_key(name),
        kind: Kind::new(BaseKind::Function),
        name: name.into(),
        container: None,
        digests: body.map(|b| Digests {
            signature: "sig".into(),
            body: b.into(),
            body_tokens: 1,
        }),
        family: Code::from("code"),
    }
}

fn snapshot(files: Vec<FileFacts>, entities: Vec<Entity>) -> Snapshot {
    let mut snapshot = Snapshot {
        run: RunInfo {
            tool_version: "test".into(),
            project_root: "/project".into(),
            options: String::new(),
        },
        units: Vec::new(),
        files,
        entities,
        outside: Vec::new(),
        relations: Vec::new(),
        losses: Vec::new(),
        diagnostics: Vec::new(),
    };
    snapshot.canonicalize();
    snapshot
}

#[test]
fn a_code_move_keeps_the_durable_id_and_its_annotation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.identity.db");
    let mut store = IdentityStore::open(&path, &IdentityOptions::default()).unwrap();
    let ids = FixedIds::default();
    let one = snapshot(
        vec![file(
            "demo/a.py",
            "def alpha(): return 1\n",
            vec![Site {
                entity: EntityId(0),
                name: FactSpan::new(4, 9),
                extent: FactSpan::new(0, 22),
                body: Some(FactSpan::new(17, 21)),
            }],
        )],
        vec![code_entity("alpha", Some("body"))],
    );
    let first = store.bind_snapshot(&one, &ids, "input-1").unwrap();
    assert_eq!(first.minted, 1);
    let entity = store.resolve("demo/a.py::alpha").unwrap();
    let annotation = store
        .add(&ids, "demo/a.py::alpha", "keep me", Some("tag"), None)
        .unwrap();
    assert_eq!(annotation.entity_id, entity.id);

    let two = snapshot(
        vec![file(
            "demo/b.py",
            "def alpha(): return 1\n",
            vec![Site {
                entity: EntityId(0),
                name: FactSpan::new(4, 9),
                extent: FactSpan::new(0, 22),
                body: Some(FactSpan::new(17, 21)),
            }],
        )],
        vec![code_entity("alpha", Some("body"))],
    );
    let second = store.bind_snapshot(&two, &ids, "input-2").unwrap();
    assert_eq!(second.moved, 1);
    let after = store.resolve("demo/b.py::alpha").unwrap();
    assert_eq!(after.id, entity.id, "the durable id follows the move");
    let detail = store.detail(&entity.id).unwrap();
    assert_eq!(detail.annotations.len(), 1);
    assert_eq!(detail.annotations[0].body, "keep me");
    assert_eq!(detail.state(), BindOutcome::Moved);
}

#[test]
fn a_note_rename_with_an_explicit_id_keeps_its_id_and_annotation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("n.identity.db");
    let mut store = IdentityStore::open(&path, &IdentityOptions::default()).unwrap();
    let ids = FixedIds::new("2026-01-01T00:00:00Z");
    let note = |path: &str, title: &str| {
        let entity = Entity {
            key: EntityKey {
                origin: EntityOriginKey {
                    pack: "notes".into(),
                    root: String::new(),
                    package: None,
                },
                parents: Vec::new(),
                own: KeyPart::new("note", title).with_discriminator("explicit-42"),
            },
            kind: Kind::new(BaseKind::Note),
            name: title.into(),
            container: None,
            digests: None,
            family: Code::from("notes"),
        };
        snapshot(
            vec![file(
                path,
                "# heading\n",
                vec![Site {
                    entity: EntityId(0),
                    name: FactSpan::new(0, 0),
                    extent: FactSpan::new(0, 9),
                    body: None,
                }],
            )],
            vec![entity],
        )
    };
    let one = note("Notes/Old.md", "Old");
    let first = store.bind_snapshot(&one, &ids, "note-1").unwrap();
    assert_eq!(first.minted, 1);
    let entity = store.resolve("Notes/Old.md").unwrap();
    store
        .add(&ids, "Notes/Old.md", "on a note", None, None)
        .unwrap();
    let two = note("Notes/New.md", "New");
    let second = store.bind_snapshot(&two, &ids, "note-2").unwrap();
    assert_eq!(second.bound, 1);
    let after = store.resolve("Notes/New.md").unwrap();
    assert_eq!(after.id, entity.id);
    let detail = store.detail(&entity.id).unwrap();
    assert_eq!(detail.annotations.len(), 1);
    assert_eq!(detail.annotations[0].body, "on a note");
}

#[test]
fn two_equally_good_candidates_keep_the_annotation_for_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("amb.identity.db");
    let mut store = IdentityStore::open(&path, &IdentityOptions::default()).unwrap();
    let ids = FixedIds::default();
    let one = snapshot(
        vec![
            file(
                "demo/p.py",
                "def shared(): pass\n",
                vec![Site {
                    entity: EntityId(0),
                    name: FactSpan::new(4, 10),
                    extent: FactSpan::new(0, 18),
                    body: Some(FactSpan::new(13, 17)),
                }],
            ),
            file(
                "demo/q.py",
                "def shared(): pass\n",
                vec![Site {
                    entity: EntityId(1),
                    name: FactSpan::new(4, 10),
                    extent: FactSpan::new(0, 18),
                    body: Some(FactSpan::new(13, 17)),
                }],
            ),
        ],
        vec![
            code_entity("shared", Some("same-body")),
            code_entity("shared", Some("same-body")),
        ],
    );
    store.bind_snapshot(&one, &ids, "amb-1").unwrap();
    let first = store.resolve("demo/p.py::shared").unwrap();
    let second = store.resolve("demo/q.py::shared").unwrap();
    let kept = store
        .add(&ids, &first.id, "annotated candidate", None, None)
        .unwrap();
    let _ = store.add(&ids, &second.id, "other candidate", None, None);

    let two = snapshot(
        vec![file(
            "demo/r.py",
            "def shared(): pass\n",
            vec![Site {
                entity: EntityId(0),
                name: FactSpan::new(4, 10),
                extent: FactSpan::new(0, 18),
                body: Some(FactSpan::new(13, 17)),
            }],
        )],
        vec![code_entity("shared", Some("same-body"))],
    );
    let summary = store.bind_snapshot(&two, &ids, "amb-2").unwrap();
    assert_eq!(summary.ambiguous, 1);
    let status = store.status().unwrap();
    assert!(
        status
            .iter()
            .any(|s| s.outcome.outcome == BindOutcome::Ambiguous)
    );
    let detail = store.detail(&first.id).unwrap();
    assert!(detail.annotations.iter().any(|a| a.id == kept.id));
    assert_eq!(detail.state(), BindOutcome::Orphaned);
    assert_eq!(store.list(&AnnotationFilter::default()).unwrap().len(), 2);
}

#[test]
fn an_old_identity_database_migrates_separately_from_the_facts_database() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../scippy-cli/tests/fixtures/identity_v1/facts.identity.db");
    let identity = dir.path().join("old.identity.db");
    fs::copy(&fixture, &identity).unwrap();
    let facts = dir.path().join("facts.db");
    {
        let mut store = IdentityStore::open(&identity, &IdentityOptions::default()).unwrap();
        assert_eq!(store.version(), 2);
        assert_eq!(store.list(&AnnotationFilter::default()).unwrap().len(), 17);
        let mut facts = FactsStore::open(&facts).unwrap();
        let snapshot = snapshot(
            vec![file(
                "demo/a.py",
                "def alpha(): pass\n",
                vec![Site {
                    entity: EntityId(0),
                    name: FactSpan::new(4, 9),
                    extent: FactSpan::new(0, 17),
                    body: Some(FactSpan::new(13, 17)),
                }],
            )],
            vec![code_entity("alpha", Some("body"))],
        );
        facts.publish(&snapshot).unwrap();
        // Reopening the migrated identity file keeps its annotations and outcomes.
        let reopened = IdentityStore::open(&identity, &IdentityOptions::default()).unwrap();
        assert_eq!(
            reopened.list(&AnnotationFilter::default()).unwrap().len(),
            17
        );
        let _ = store.accept_all(scippy_store::Tier::T1);
    }
}
