//! Publish a snapshot and read it again.

use std::collections::BTreeMap;
use std::sync::{Arc, Barrier};

use rusqlite::Connection;
use scippy_model::{
    AnalysisDiagnostic, AnalysisInput, DeclKind, EdgeKind, EntityId, InputLoss, LossReason,
    Outcome, ReferenceKind, RootMode, Severity, Site, Snapshot, Span, Stage, Target,
};
use scippy_store::{FactsStore, PublishOptions, StoreError, snapshot_digest};

use crate::support::*;

fn options(strict: bool) -> PublishOptions {
    PublishOptions {
        strict,
        ..PublishOptions::default()
    }
}

fn diagnostic(message: &str) -> AnalysisDiagnostic {
    AnalysisDiagnostic {
        severity: Severity::Warning,
        stage: Stage::Parse,
        file: Some("a.py".into()),
        range: Some((1, 2)),
        code: "repaired-syntax".into(),
        message: message.into(),
    }
}

fn input(path: &str, sha256: Option<&str>) -> AnalysisInput {
    AnalysisInput {
        path: path.into(),
        real_path: None,
        sha256: sha256.map(str::to_owned),
    }
}

fn site() -> Site {
    Site {
        entity: EntityId(0),
        kind: DeclKind::Function,
        name: Span::new(4, 5),
        extent: Span::new(0, 9),
        body: Some(Span::new(6, 9)),
        container: None,
    }
}

fn lossy() -> Snapshot {
    let mut s = one("t");
    s.files.push(lost("b.py", LossReason::SyntaxError));
    s.losses = vec![InputLoss::at_text("b.py", LossReason::SyntaxError)];
    s
}

fn other_root(mut s: Snapshot) -> Snapshot {
    s.run.project_root = "/other".into();
    s
}

/// A snapshot that fills every part.
fn full() -> Snapshot {
    let mut s = rich();
    s.run.options = "o".into();
    s.run.root_mode = RootMode::LinksOnly;
    s.run.shards = vec!["app".into(), "lib".into()];
    s.run.inputs = vec![input("pyproject.toml", Some("aa")), input("x.json", None)];
    s.files[0].sites = vec![site()];
    s.files[0].references[1].kind = Some(ReferenceKind::Member);
    s.files[1].stale = true;
    s.files[1].real_path = Some("/real/b.py".into());
    s.files.push(lost("c.py", LossReason::SyntaxError));
    s.losses = vec![InputLoss::at_text("c.py", LossReason::SyntaxError)];
    s.diagnostics = vec![diagnostic("first"), diagnostic("second")];
    s
}

#[test]
fn a_new_store_reads_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert!(store(dir.path()).read().unwrap().is_none());
}

#[test]
fn a_read_gives_the_published_snapshot() {
    for snapshot in [empty(), full()] {
        assert_eq!(facts_of(&snapshot).snapshot, snapshot);
    }
}

#[test]
fn a_reopened_store_holds_the_revision_and_counts_on() {
    let dir = tempfile::tempdir().unwrap();
    publish(&mut store(dir.path()), &full());
    let mut again = store(dir.path());
    assert_eq!(read(&mut again).snapshot, full());
    assert_eq!(publish(&mut again, &one("t")), 2);
}

#[test]
fn the_revision_records_the_digest_and_the_options() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    let options = PublishOptions {
        strict: true,
        replace_root_set: false,
        scip_sha256: "abc".into(),
        scip_size: 7,
    };
    let published = store.publish(&rich(), &options).unwrap();
    assert_eq!((published.revision, published.skipped), (1, false));
    let revision = read(&mut store).revision;
    assert_eq!(revision.id, 1);
    assert_eq!(revision.digest, snapshot_digest(&rich()).unwrap());
    assert!(revision.strict);
    assert_eq!(revision.scip_sha256, "abc");
    assert_eq!(revision.scip_size, 7);
    assert_eq!(revision.created_at.len(), "2000-01-01T00:00:00Z".len());
}

#[test]
fn equal_facts_keep_the_revision_and_its_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    publish(&mut store, &full());
    // A fixed old time shows whether the row was written again.
    Connection::open(dir.path().join("facts.sqlite"))
        .unwrap()
        .execute(
            "UPDATE revision SET created_at = '2001-02-03T04:05:06Z'",
            [],
        )
        .unwrap();
    let before = read(&mut store);
    let again = store.publish(&full(), &PublishOptions::default()).unwrap();
    assert_eq!((again.revision, again.skipped), (1, true));
    assert_eq!(read(&mut store), before);
    assert_eq!(before.revision.created_at, "2001-02-03T04:05:06Z");
}

#[test]
fn every_change_of_a_fact_or_an_option_gets_the_next_id() {
    type Change = fn(&mut Snapshot, &mut PublishOptions);
    let changes: [(&str, Change); 30] = [
        ("tool version", |s, _| s.run.tool_version = "other".into()),
        ("run options", |s, _| s.run.options = "other".into()),
        ("root mode", |s, _| s.run.root_mode = RootMode::ProjectOnly),
        ("shards", |s, _| s.run.shards = vec!["lib".into()]),
        ("support input", |s, _| {
            s.run.inputs = vec![input("pyproject.toml", Some("bb"))]
        }),
        ("file path", |s, _| s.files[1] = indexed("z.py", "b")),
        ("file status", |s, _| {
            s.files[1].status = scippy_model::FileStatus::Lost(LossReason::BindError)
        }),
        ("pack", |s, _| s.files[0].pack = None),
        ("language", |s, _| {
            s.files[0].language = Some("Other".into())
        }),
        ("real path", |s, _| s.files[0].real_path = Some("/r".into())),
        ("hash", |s, _| s.files[0].sha256 = Some("00".into())),
        ("size", |s, _| s.files[0].size = Some(99)),
        ("stale", |s, _| s.files[0].stale = true),
        ("reference span", |s, _| {
            s.files[0].references[0].span.end += 1
        }),
        ("reference use", |s, _| {
            s.files[0].references[1].usage = scippy_model::ReferenceUse::Embed
        }),
        ("reference kind", |s, _| {
            s.files[0].references[1].kind = Some(ReferenceKind::Plain)
        }),
        ("reference outcome", |s, _| {
            s.files[0].references[1].outcome = Outcome::Unresolved { reason: "r".into() }
        }),
        ("site", |s, _| s.files[0].sites = vec![site()]),
        ("entity name", |s, _| s.entities[0].name = "other".into()),
        ("outside name", |s, _| s.outside[0].name = "other".into()),
        ("edge", |s, _| s.edges[0].kind = EdgeKind::Alias),
        ("edge link", |s, _| s.edges[0].link = link_state("missing")),
        ("edge gone", |s, _| s.edges.clear()),
        ("loss", |s, _| {
            s.losses = vec![InputLoss::run(LossReason::NonUtf8Path)]
        }),
        ("diagnostic", |s, _| s.diagnostics = vec![diagnostic("new")]),
        ("file added", |s, _| s.files.push(indexed("z.py", "z"))),
        ("entity added", |s, _| {
            s.entities.push(entity("g . . . z.", 0))
        }),
        ("strict", |_, o| o.strict = true),
        ("SCIP hash", |_, o| o.scip_sha256 = "other".into()),
        ("SCIP size", |_, o| o.scip_size = 1),
    ];
    for (name, change) in changes {
        let dir = tempfile::tempdir().unwrap();
        let mut store = store(dir.path());
        publish(&mut store, &rich());
        let (mut snapshot, mut options) = (rich(), PublishOptions::default());
        change(&mut snapshot, &mut options);
        let changed = store.publish(&snapshot, &options).unwrap();
        assert_eq!((changed.revision, changed.skipped), (2, false), "{name}");
        assert_eq!(read(&mut store).snapshot, snapshot, "{name}");
        let again = store.publish(&snapshot, &options).unwrap();
        assert_eq!((again.revision, again.skipped), (2, true), "{name}");
    }
}

#[test]
fn facts_that_come_back_get_a_new_id() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    let ids: Vec<_> = ["a", "b", "a", "b"]
        .map(|t| publish(&mut store, &one(t)))
        .into();
    assert_eq!(ids, [1, 2, 3, 4]);
}

#[test]
fn another_project_root_is_refused_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    publish(&mut store, &one("a"));
    let before = read(&mut store);
    // Equal facts except the root are refused too.
    for target in ["a", "b"] {
        match store.publish(&other_root(one(target)), &PublishOptions::default()) {
            Err(StoreError::RootSetMismatch { stored, requested }) => {
                assert_eq!(
                    (stored.as_str(), requested.as_str()),
                    ("/project", "/other")
                );
            }
            other => panic!("expected a mismatch, got {other:?}"),
        }
    }
    assert_eq!(read(&mut store), before);
}

#[test]
fn another_project_root_is_refused_before_the_closure_runs() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    publish(&mut store, &one("a"));
    let refused = store.publish_with(
        &other_root(one("b")),
        &PublishOptions::default(),
        |_, _| -> Result<(), StoreError> { panic!("the closure must not run") },
    );
    assert!(matches!(refused, Err(StoreError::RootSetMismatch { .. })));
}

#[test]
fn replace_root_set_takes_another_root() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    publish(&mut store, &one("a"));
    let replace = PublishOptions {
        replace_root_set: true,
        ..PublishOptions::default()
    };
    let replaced = store.publish(&other_root(one("b")), &replace).unwrap();
    assert_eq!(replaced.revision, 2);
    assert_eq!(read(&mut store).snapshot, other_root(one("b")));
    // The new root is now the stored one.
    let refused = store.publish(&one("a"), &PublishOptions::default());
    assert!(matches!(refused, Err(StoreError::RootSetMismatch { .. })));
}

#[test]
fn a_strict_publish_of_lost_input_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    let refused = store.publish_with(&lossy(), &options(true), |_, _| -> Result<(), StoreError> {
        panic!("the closure must not run")
    });
    assert!(matches!(refused, Err(StoreError::Incomplete)));
    assert!(store.read().unwrap().is_none());
}

#[test]
fn a_publish_that_is_not_strict_keeps_lost_input() {
    let facts = facts_of(&lossy());
    assert!(!facts.revision.strict);
    assert_eq!(facts.snapshot.losses, lossy().losses);
    assert!(!facts.snapshot.input_complete());
}

#[test]
fn an_error_of_the_closure_leaves_the_facts_as_they_were() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    let fail = |store: &mut FactsStore, snapshot: &Snapshot| {
        let result = store.publish_with(
            snapshot,
            &PublishOptions::default(),
            |_, _| -> Result<(), StoreError> { Err(StoreError::Storage("injected".into())) },
        );
        assert!(matches!(result, Err(StoreError::Storage(m)) if m == "injected"));
    };
    fail(&mut store, &one("a"));
    assert!(store.read().unwrap().is_none());
    publish(&mut store, &one("a"));
    let before = read(&mut store);
    fail(&mut store, &full());
    assert_eq!(read(&mut store), before);
    // The failed publish used no id.
    assert_eq!(publish(&mut store, &one("b")), 2);
}

#[test]
fn the_closure_gets_the_digest_and_its_result_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    let (published, digest) = store
        .publish_with(&rich(), &PublishOptions::default(), |digest, previous| {
            assert!(previous.is_none());
            Ok(digest.to_owned())
        })
        .unwrap();
    assert_eq!(published.revision, 1);
    assert_eq!(digest, snapshot_digest(&rich()).unwrap());
}

#[test]
fn previous_holds_the_indexed_files_with_hashes_and_the_old_digest() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    let mut old = empty();
    let mut no_hash = indexed("stub.py", "");
    no_hash.sha256 = None;
    // A lost file can have a hash. It is still not indexed.
    let mut failed = lost("bad.py", LossReason::SyntaxError);
    failed.sha256 = Some("ff".into());
    old.files = vec![indexed("a.py", "a"), failed, indexed("c.py", "c"), no_hash];
    old.canonicalize();
    publish(&mut store, &old);
    let want: BTreeMap<String, String> = [("a.py", "a"), ("c.py", "c")]
        .map(|(path, text)| (path.to_owned(), scippy_model::sha256_hex(text.as_bytes())))
        .into();
    // A publish that is skipped gets the same files as one that writes.
    for next in [old.clone(), one("t")] {
        let (_, previous) = store
            .publish_with(&next, &PublishOptions::default(), |_, previous| {
                Ok(previous)
            })
            .unwrap();
        let previous = previous.expect("a revision was stored");
        assert_eq!(previous.input_digest, snapshot_digest(&old).unwrap());
        assert_eq!(previous.files, want);
    }
}

#[test]
fn the_digest_follows_the_facts_only() {
    assert_eq!(
        snapshot_digest(&full()).unwrap(),
        snapshot_digest(&full()).unwrap()
    );
    assert_ne!(
        snapshot_digest(&one("a")).unwrap(),
        snapshot_digest(&one("b")).unwrap()
    );
    assert_eq!(snapshot_digest(&empty()).unwrap().len(), 64);
}

#[test]
fn a_stored_value_that_does_not_read_is_an_error() {
    for sql in [
        "UPDATE file SET facts = 'bogus'",
        "UPDATE file SET value = '{}'",
        "UPDATE outside SET value = 'bogus'",
        "DELETE FROM part WHERE name = 'run'",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = store(dir.path());
        publish(&mut store, &rich());
        Connection::open(dir.path().join("facts.sqlite"))
            .unwrap()
            .execute(sql, [])
            .unwrap();
        assert!(matches!(store.read(), Err(StoreError::Storage(_))), "{sql}");
    }
}

#[test]
fn concurrent_publishers_take_turns_and_get_distinct_ids() {
    let dir = tempfile::tempdir().unwrap();
    let start = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let mut store = store(dir.path());
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                start.wait();
                publish(&mut store, &one(&format!("t{i}")))
            })
        })
        .collect();
    let mut ids: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    ids.sort_unstable();
    assert_eq!(ids, (1..=8).collect::<Vec<_>>());
}

#[test]
fn a_reader_sees_one_whole_revision_while_a_writer_publishes() {
    // The revision `n` holds `n` files and `n` external symbols with the number `n`.
    fn numbered(n: i64) -> Snapshot {
        let mut s = empty();
        for i in 0..n {
            let symbol = format!("g . . . r{n:03}_{i:03}.");
            s.outside.push(outside(&symbol));
            let mut file = indexed(&format!("f{i:03}.py"), "x");
            let target = Target::Outside(scippy_model::OutsideId(i as u32));
            file.references = vec![reference(0, Outcome::resolved(target))];
            s.files.push(file);
        }
        s
    }
    let dir = tempfile::tempdir().unwrap();
    let mut reader = store(dir.path());
    let mut writer = store(dir.path());
    let handle = std::thread::spawn(move || {
        for n in 1..=60 {
            publish(&mut writer, &numbered(n));
        }
    });
    let mut last = 0;
    while last < 60 {
        let done = handle.is_finished();
        if let Some(facts) = reader.read().unwrap() {
            last = facts.revision.id;
            assert_eq!(facts.snapshot, numbered(last));
            assert_eq!(
                facts.revision.digest,
                snapshot_digest(&facts.snapshot).unwrap()
            );
        }
        // A writer that stopped early must not keep this loop running.
        if done {
            break;
        }
    }
    handle.join().unwrap();
    assert_eq!(last, 60);
}
