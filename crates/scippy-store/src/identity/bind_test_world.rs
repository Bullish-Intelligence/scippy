//! A test world: an identity store that binds one snapshot after another.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rusqlite::Connection;
use scippy_model::{
    BaseKind, Declaration, Entity, EntityKey, EntityOriginKey, FileFacts, FileIx, FileStatus,
    KeyPart, Kind, ProjectRelativePath, RunInfo, Snapshot, sha256_hex,
};

use crate::identity::{IdentityOptions, IdentityStore};
use crate::*;

/// One file of a snapshot.
pub(super) fn file_facts(path: &str, source: &str) -> FileFacts {
    FileFacts {
        path: ProjectRelativePath::new(path).unwrap(),
        status: FileStatus::Indexed,
        pack: None,
        language: None,
        real_path: None,
        sha256: Some(sha256_hex(source.as_bytes())),
        size: Some(source.len() as u64),
        stale: false,
        references: Vec::new(),
        sites: Vec::new(),
    }
}

/// One declared entity. The binder does not read the entity key.
pub(super) fn entity(
    family: &str,
    file: usize,
    kind: &str,
    name: &str,
    symbol: String,
    declaration: Declaration,
) -> Entity {
    Entity {
        key: EntityKey {
            origin: EntityOriginKey {
                pack: "test".into(),
                root: String::new(),
                package: None,
            },
            parents: Vec::new(),
            own: KeyPart::new("term", name),
        },
        kind: Kind::new(BaseKind::Other).with_label(kind),
        name: name.into(),
        symbol,
        file: FileIx(file as u32),
        declaration: Some(declaration),
        container: None,
        digests: None,
        family: family.into(),
    }
}

/// A snapshot of one run. `options` stands for the settings of the run.
pub(super) fn snapshot(files: Vec<FileFacts>, entities: Vec<Entity>, options: &str) -> Snapshot {
    Snapshot {
        run: RunInfo {
            options: options.into(),
            ..RunInfo::default()
        },
        files,
        entities,
        outside: Vec::new(),
        edges: Vec::new(),
        losses: Vec::new(),
        diagnostics: Vec::new(),
    }
}

/// The digest of the facts input: the options and the content of each file.
pub(super) fn input_digest(snapshot: &Snapshot) -> String {
    let mut text = format!("{}\n", snapshot.run.options);
    for f in &snapshot.files {
        text += &format!("{} {:?}\n", f.path.as_str(), f.sha256);
    }
    sha256_hex(text.as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub id: String,
    pub kind: String,
    pub path: String,
    pub name: String,
    pub container: String,
    pub key: String,
    pub parent: Option<String>,
    pub outcome: Option<String>,
    pub tier: Option<String>,
}

impl Row {
    /// `matched`, `moved:T3`, `ambiguous:M5`, or `orphaned`.
    pub fn state(&self) -> String {
        match (&self.outcome, &self.tier) {
            (None, _) => "matched".into(),
            (Some(o), Some(t)) => format!("{o}:{t}"),
            (Some(o), None) => o.clone(),
        }
    }
}

pub(super) struct World {
    pub dir: tempfile::TempDir,
    pub ids: FixedIds,
    /// The digest and the files of the last run that reached the facts store.
    previous: Option<PreviousFiles>,
}

impl World {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            ids: FixedIds::default(),
            previous: None,
        }
    }

    pub fn identity_path(&self) -> PathBuf {
        self.dir.path().join("layer.identity.db")
    }

    pub fn store(&self) -> IdentityStore {
        IdentityStore::open(self.identity_path(), &IdentityOptions::default()).unwrap()
    }

    /// The options of a run over `snapshot` that follows the last published run.
    pub fn options(&self, snapshot: &Snapshot) -> BindOptions {
        let mut options = BindOptions::new(input_digest(snapshot));
        options.previous = self.previous.clone();
        options
    }

    /// Bind one run, and remember its files for the next one.
    pub fn bind(&mut self, snapshot: &Snapshot) -> BindReport {
        let options = self.options(snapshot);
        let report = self.store().bind(snapshot, &options, &self.ids).unwrap();
        self.previous = Some(PreviousFiles {
            input_digest: options.input_digest,
            files: snapshot
                .files
                .iter()
                .filter_map(|f| Some((f.path.as_str().to_owned(), f.sha256.clone()?)))
                .collect::<BTreeMap<_, _>>(),
        });
        report
    }

    pub fn db(&self) -> Connection {
        Connection::open(self.identity_path()).unwrap()
    }

    /// Every entity with its current locator and its state.
    pub fn rows(&self) -> Vec<Row> {
        let db = self.db();
        let mut st = db
            .prepare(
                "SELECT e.id, e.kind, l.path, l.name, l.container, l.key, e.parent_id,
                        o.outcome, o.tier
                 FROM entity e JOIN locator l ON l.entity_id = e.id AND l.seq = 0
                 LEFT JOIN outcome o ON o.entity_id = e.id ORDER BY e.id",
            )
            .unwrap();
        st.query_map([], |r| {
            Ok(Row {
                id: r.get(0)?,
                kind: r.get(1)?,
                path: r.get(2)?,
                name: r.get(3)?,
                container: r.get(4)?,
                key: r.get(5)?,
                parent: r.get(6)?,
                outcome: r.get(7)?,
                tier: r.get(8)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// The row of an entity id.
    pub fn by_id(&self, id: &str) -> Row {
        self.rows().into_iter().find(|r| r.id == id).unwrap()
    }

    /// The candidates of an entity that has an outcome.
    pub fn candidates_of(&self, id: &str) -> Vec<String> {
        let text: Option<String> = self
            .db()
            .query_row(
                "SELECT candidates FROM outcome WHERE entity_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        text.map(|t| serde_json::from_str(&t).unwrap())
            .unwrap_or_default()
    }
}
