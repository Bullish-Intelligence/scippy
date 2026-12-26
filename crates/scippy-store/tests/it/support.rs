//! Snapshots that the tests write by hand.

use std::path::Path;

use scippy_model::{
    AmbiguityKind, BaseKind, Bound, Candidates, Edge, EdgeKind, Entity, EntityId, EntityKey,
    EntityOriginKey, FileFacts, FileIx, FileStatus, KeptBound, KeyPart, Kind, Link, LossReason,
    Outcome, OutsideEntity, OutsideId, ProjectRelativePath, Reference, ReferenceUse, RunInfo,
    Snapshot, Span, Target, sha256_hex,
};
use scippy_store::{Facts, FactsStore, PublishOptions};

/// A snapshot of the project `/project` with no facts.
pub fn empty() -> Snapshot {
    Snapshot {
        run: RunInfo {
            tool_version: "test".into(),
            project_root: "/project".into(),
            ..RunInfo::default()
        },
        files: Vec::new(),
        entities: Vec::new(),
        outside: Vec::new(),
        edges: Vec::new(),
        losses: Vec::new(),
        diagnostics: Vec::new(),
    }
}

/// An indexed file that has this text.
pub fn indexed(path: &str, text: &str) -> FileFacts {
    FileFacts {
        path: ProjectRelativePath::new(path).expect("a valid path"),
        status: FileStatus::Indexed,
        pack: Some("python".into()),
        language: Some("Python".into()),
        real_path: None,
        sha256: Some(sha256_hex(text.as_bytes())),
        size: Some(text.len() as u64),
        stale: false,
        references: Vec::new(),
        sites: Vec::new(),
    }
}

/// A file that the run did not index. It has no hash.
pub fn lost(path: &str, reason: LossReason) -> FileFacts {
    FileFacts {
        status: FileStatus::Lost(reason),
        language: None,
        sha256: None,
        size: None,
        ..indexed(path, "")
    }
}

/// A function with this symbol, declared in the file with this index.
pub fn entity(symbol: &str, file: u32) -> Entity {
    Entity {
        key: EntityKey {
            origin: EntityOriginKey {
                pack: "python".into(),
                root: String::new(),
                package: None,
            },
            parents: Vec::new(),
            own: KeyPart::new("value", format!("{symbol} in {file}")),
        },
        kind: Kind::new(BaseKind::Function).with_label("Function"),
        name: symbol.trim_start_matches("g . . . ").into(),
        symbol: symbol.into(),
        file: FileIx(file),
        declaration: None,
        container: None,
        digests: None,
        family: "code".into(),
    }
}

/// An external symbol that no record describes.
pub fn outside(symbol: &str) -> OutsideEntity {
    OutsideEntity {
        key: symbol.into(),
        kind: Kind::new(BaseKind::Other),
        name: String::new(),
    }
}

pub fn local_entity(index: u32) -> Target {
    Target::Entity(EntityId(index))
}

pub fn external(index: u32) -> Target {
    Target::Outside(OutsideId(index))
}

/// A use of a target at the byte `start`.
pub fn reference(start: u32, outcome: Outcome<Target>) -> Reference {
    Reference {
        span: Span::new(start, start + 1),
        usage: ReferenceUse::Use,
        kind: None,
        outcome,
    }
}

pub fn used(usage: ReferenceUse, start: u32, target: Target) -> Reference {
    Reference {
        usage,
        ..reference(start, Outcome::resolved(target))
    }
}

pub fn limited(start: u32, target: Target) -> Reference {
    reference(
        start,
        Outcome::Resolved {
            target,
            limit: Some(KeptBound::Work),
        },
    )
}

pub fn ambiguous(first: Target, second: Target) -> Outcome<Target> {
    Outcome::Ambiguous {
        candidates: Candidates::new(vec![first, second]).expect("two candidates"),
        kind: AmbiguityKind::Competing,
        unordered: false,
    }
}

pub fn edge(kind: EdgeKind, file: u32, span: Option<(u32, u32)>, to: Outcome<Target>) -> Edge {
    Edge {
        kind,
        file: FileIx(file),
        span: span.map(|(start, end)| Span::new(start, end)),
        from: None,
        to,
        link: None,
    }
}

pub fn link_state(state: &str) -> Option<Link> {
    Some(Link {
        state: Some(state.into()),
        ..Link::default()
    })
}

/// One file with one reference to the external symbol `target`.
pub fn one(target: &str) -> Snapshot {
    let mut s = empty();
    s.outside = vec![outside(target)];
    let mut file = indexed("a.py", "x = 1\n");
    file.references = vec![reference(0, Outcome::resolved(external(0)))];
    s.files = vec![file];
    s
}

/// Two files with a global function, a `local 0` in each file, and an external symbol.
pub fn rich() -> Snapshot {
    let mut s = empty();
    s.entities = vec![
        entity("g . . . f().", 0),
        entity("local 0", 0),
        entity("local 0", 1),
    ];
    s.outside = vec![outside("g . . . ext.")];
    let (f, local_a, local_b, ext) = (
        local_entity(0),
        local_entity(1),
        local_entity(2),
        external(0),
    );
    let mut a = indexed("a.py", "a");
    a.references = vec![
        used(ReferenceUse::Definition, 4, f),
        used(ReferenceUse::Use, 14, f),
        used(ReferenceUse::Use, 16, local_a),
        used(ReferenceUse::Import, 22, ext),
        limited(30, f),
        reference(
            40,
            Outcome::Unresolved {
                reason: "no-path".into(),
            },
        ),
        reference(42, Outcome::Bounded { bound: Bound::Work }),
        reference(44, ambiguous(f, ext)),
    ];
    let mut b = indexed("b.py", "b");
    b.references = vec![used(ReferenceUse::Use, 0, local_b)];
    s.files = vec![a, b];
    s.edges = vec![edge(
        EdgeKind::Import,
        0,
        Some((22, 23)),
        Outcome::resolved(ext),
    )];
    s.canonicalize();
    s
}

pub fn store(dir: &Path) -> FactsStore {
    FactsStore::open(dir.join("facts.sqlite")).expect("the store opens")
}

pub fn publish(store: &mut FactsStore, snapshot: &Snapshot) -> i64 {
    store
        .publish(snapshot, &PublishOptions::default())
        .expect("the publish succeeds")
        .revision
}

pub fn read(store: &mut FactsStore) -> Facts {
    store
        .read()
        .expect("the store reads")
        .expect("a revision is published")
}

/// The facts of a snapshot after a publish and a read.
pub fn facts_of(snapshot: &Snapshot) -> Facts {
    let dir = tempfile::tempdir().unwrap();
    let mut store = store(dir.path());
    publish(&mut store, snapshot);
    read(&mut store)
}
