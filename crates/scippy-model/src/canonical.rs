//! The canonical fact set: one typed result of a run, and the stable keys of its entities.
//!
//! Every projection (the store, the SCIP export, the report) reads this value. A reference
//! carries a local entity id or outside id from the kernel to every projection: nothing is
//! flattened to a span and joined back. Persisted keys hold the stable unit origin, the
//! structural container path, and the namespace, name and optional structural discriminator of
//! the entity. Run-local ids never enter a key.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::candidates::Candidates;
use crate::kind::{DeclKind, Role};
use crate::loss::{InputLoss, LossReason};
use crate::path::ProjectRelativePath;
use crate::records::{AmbiguityKind, AnalysisDiagnostic};

/// A stable text supplied by a pack or by the kernel's closed vocabulary.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Code(Arc<str>);

impl Code {
    pub fn new(text: impl Into<String>) -> Self {
        Self(Arc::from(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Code {
    fn from(text: &str) -> Self {
        Self(Arc::from(text))
    }
}

impl From<String> for Code {
    fn from(text: String) -> Self {
        Self(Arc::from(text))
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A run-local id of an entity in one fact set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntityId(pub u32);

/// A run-local id of an outside entity, such as a builtin or an external module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OutsideId(pub u32);

/// An index into [`Snapshot::files`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FileIx(pub u32);

/// A half-open byte span in one file.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub const fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    pub fn contains(self, other: Span) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    pub fn len(self) -> u32 {
        self.end - self.start
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// The stable origin of the entities of one unit: the pack and the unit root (or package).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EntityOriginKey {
    /// The pack that produced the file.
    pub pack: Code,
    /// The root or unit that holds the file, relative to the project root. Another root is a
    /// distinct origin, even when two roots hold the same relative path.
    pub root: String,
    /// The package manager, name and version of the symbols, when the pack supplies one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageKey>,
}

/// The package part of a key. It is also the package part of a SCIP symbol.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PackageKey {
    pub manager: String,
    pub name: String,
    pub version: String,
}

/// One component of an entity key: a namespace, a local name, and an optional structural
/// discriminator (for example an overload signature).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct KeyPart {
    /// The namespace code, such as `value`, `type` or `namespace`.
    pub ns: Code,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator: Option<String>,
}

impl KeyPart {
    pub fn new(ns: impl Into<Code>, name: impl Into<String>) -> Self {
        Self {
            ns: ns.into(),
            name: name.into(),
            discriminator: None,
        }
    }

    pub fn with_discriminator(mut self, discriminator: impl Into<String>) -> Self {
        self.discriminator = Some(discriminator.into());
        self
    }
}

/// The structural identity of an entity, stable across runs and allocation orders.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EntityKey {
    pub origin: EntityOriginKey,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<KeyPart>,
    pub own: KeyPart,
}

/// The closed base kind of an entity, with an optional open pack label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BaseKind {
    Module,
    Class,
    Function,
    Method,
    Variable,
    Parameter,
    Field,
    Type,
    Section,
    Anchor,
    Alias,
    Note,
    Block,
    Other,
}

/// A kind: a closed base kind plus an open label supplied by the pack.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Kind {
    pub base: BaseKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Code>,
}

impl Kind {
    pub fn new(base: BaseKind) -> Self {
        Self { base, label: None }
    }

    pub fn with_label(mut self, label: impl Into<Code>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn from_decl(kind: DeclKind) -> Self {
        let base = match kind {
            DeclKind::Class | DeclKind::Interface | DeclKind::Enum => BaseKind::Class,
            DeclKind::Function => BaseKind::Function,
            DeclKind::Variable => BaseKind::Variable,
            DeclKind::Parameter => BaseKind::Parameter,
            DeclKind::Field => BaseKind::Field,
            DeclKind::TypeAlias | DeclKind::TypeParameter => BaseKind::Type,
            DeclKind::Namespace => BaseKind::Type,
            DeclKind::Module => BaseKind::Module,
            DeclKind::Section => BaseKind::Section,
            DeclKind::Anchor => BaseKind::Anchor,
            DeclKind::Alias => BaseKind::Alias,
        };
        Self {
            base,
            label: Some(kind.code().into()),
        }
    }
}

/// The digests of a declaration with a body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Digests {
    pub signature: String,
    pub body: String,
    pub body_tokens: u32,
}

/// One named entity of the fact set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entity {
    pub key: EntityKey,
    pub kind: Kind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digests: Option<Digests>,
    /// The identity family: `code` or `notes` (open).
    pub family: Code,
}

/// An entity that no file of the project declares: a builtin, an external module, or a virtual
/// symbol such as a tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideEntity {
    pub key: String,
    pub kind: Kind,
    pub name: String,
}

/// A definition site of an entity inside one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub entity: EntityId,
    pub name: Span,
    pub extent: Span,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Span>,
}

/// What a reference resolved to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Entity(EntityId),
    Outside(OutsideId),
}

/// The one outcome of a reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Resolved(Target),
    Ambiguous {
        candidates: Candidates<Target>,
        kind: AmbiguityKind,
    },
    Unresolved {
        reason: Code,
        exact: bool,
    },
}

impl Outcome {
    pub fn unresolved(reason: impl Into<Code>) -> Self {
        Self::Unresolved {
            reason: reason.into(),
            exact: true,
        }
    }
}

/// One reference in one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    pub span: Span,
    pub role: Role,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<Code>,
}

/// How a relation starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RelationEnd {
    Entity(EntityId),
    Outside(OutsideId),
    File(FileIx),
}

/// The kind of a relation: closed core kinds plus an open pack kind.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RelationKind {
    Inherits,
    Overrides,
    Link,
    Embed,
    Other(Code),
}

/// A typed relation between entities or files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub kind: RelationKind,
    pub from: RelationEnd,
    pub to: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<(FileIx, Span)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Code>,
}

/// What the run did with one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileStatus {
    Indexed { repaired: bool, partial: bool },
    Lost(LossReason),
}

/// The facts of one accepted file: its status and its references and sites.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFacts {
    pub path: ProjectRelativePath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    pub status: FileStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The text that the byte spans refer to, when a projection needs line positions. It is
    /// not persisted in a fact key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Arc<str>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<Site>,
}

/// The identity and options of one run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInfo {
    pub tool_version: String,
    pub project_root: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub options: String,
}

/// One root or package unit of the snapshot, with its content digest.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Unit {
    pub root: String,
    pub digest: String,
}

/// The one canonical result of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub run: RunInfo,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub units: Vec<Unit>,
    pub files: Vec<FileFacts>,
    pub entities: Vec<Entity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside: Vec<OutsideEntity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relations: Vec<Relation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub losses: Vec<InputLoss>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<AnalysisDiagnostic>,
}

impl Snapshot {
    /// Put the facts in their canonical order. The order depends only on the values, never on
    /// the order in which an allocation produced them.
    pub fn canonicalize(&mut self) {
        self.units.sort();
        self.outside
            .sort_by(|a, b| (&a.key, &a.name).cmp(&(&b.key, &b.name)));
        let mut order: Vec<usize> = (0..self.entities.len()).collect();
        order.sort_by(|a, b| self.entities[*a].key.cmp(&self.entities[*b].key));
        // Remap entity references through the sorted order.
        let mut remap = vec![EntityId(0); self.entities.len()];
        for (new, old) in order.iter().enumerate() {
            remap[*old] = EntityId(new as u32);
        }
        self.entities = order
            .into_iter()
            .map(|i| self.entities[i].clone())
            .collect();
        for entity in &mut self.entities {
            entity.container = entity.container.map(|id| remap[id.0 as usize]);
        }
        for file in &mut self.files {
            for site in &mut file.sites {
                site.entity = remap[site.entity.0 as usize];
            }
            for reference in &mut file.references {
                remap_outcome(&mut reference.outcome, &remap);
            }
            file.references
                .sort_by_key(|r| (r.span.start, r.span.end, r.role));
            file.sites
                .sort_by_key(|s| (s.name.start, s.name.end, s.entity));
        }
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        for relation in &mut self.relations {
            if let RelationEnd::Entity(id) = &mut relation.from {
                *id = remap[id.0 as usize];
            }
            remap_outcome(&mut relation.to, &remap);
        }
        self.relations
            .sort_by(|a, b| (&a.kind, a.from, &a.at).cmp(&(&b.kind, b.from, &b.at)));
        self.losses.sort();
        self.losses.dedup();
    }
}

fn remap_outcome(outcome: &mut Outcome, remap: &[EntityId]) {
    match outcome {
        Outcome::Resolved(Target::Entity(id)) => *id = remap[id.0 as usize],
        Outcome::Ambiguous { candidates, .. } => {
            let mut targets: Vec<Target> = candidates
                .iter()
                .map(|target| match target {
                    Target::Entity(id) => Target::Entity(remap[id.0 as usize]),
                    Target::Outside(id) => Target::Outside(*id),
                })
                .collect();
            targets.sort_by_key(|t| match t {
                Target::Entity(id) => (0u8, id.0),
                Target::Outside(id) => (1u8, id.0),
            });
            if let Ok(sorted) = Candidates::new(targets) {
                *candidates = sorted;
            }
        }
        Outcome::Resolved(Target::Outside(_)) | Outcome::Unresolved { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(path: &str, parents: &[&str], name: &str, ns: &str) -> EntityKey {
        EntityKey {
            origin: EntityOriginKey {
                pack: "python".into(),
                root: "".into(),
                package: None,
            },
            parents: parents.iter().map(|p| KeyPart::new("type", *p)).collect(),
            own: KeyPart::new(ns, name).with_discriminator(path),
        }
    }

    fn snapshot(order: &[usize]) -> Snapshot {
        let all = [
            Entity {
                key: key("a.py", &[], "alpha", "term"),
                kind: Kind::new(BaseKind::Class),
                name: "alpha".into(),
                container: None,
                digests: None,
                family: "code".into(),
            },
            Entity {
                key: key("a.py", &["alpha"], "method", "method"),
                kind: Kind::new(BaseKind::Method),
                name: "method".into(),
                container: Some(EntityId(0)),
                digests: Some(Digests {
                    signature: "0001".into(),
                    body: "0002".into(),
                    body_tokens: 3,
                }),
                family: "code".into(),
            },
            Entity {
                key: key("b.py", &[], "beta", "term"),
                kind: Kind::new(BaseKind::Function),
                name: "beta".into(),
                container: None,
                digests: None,
                family: "code".into(),
            },
        ];
        let mut entities: Vec<Entity> = order.iter().map(|i| all[*i].clone()).collect();
        // Remap containers under the chosen allocation order.
        let mut old_to_new = vec![EntityId(0); all.len()];
        for (new, old) in order.iter().enumerate() {
            old_to_new[*old] = EntityId(new as u32);
        }
        for (new, old) in order.iter().enumerate() {
            entities[new].container = all[*old].container.map(|c| old_to_new[c.0 as usize]);
        }
        let mut snap = Snapshot {
            run: RunInfo {
                tool_version: "t".into(),
                project_root: "/p".into(),
                options: String::new(),
            },
            units: Vec::new(),
            files: vec![FileFacts {
                path: ProjectRelativePath::new("a.py").unwrap(),
                pack: Some("python".into()),
                status: FileStatus::Indexed {
                    repaired: false,
                    partial: false,
                },
                sha256: None,
                source: None,
                stale: false,
                references: vec![
                    Reference {
                        span: Span::new(0, 3),
                        role: Role::Reference,
                        outcome: Outcome::Resolved(Target::Entity(old_to_new[1])),
                        route: Some("scope".into()),
                    },
                    Reference {
                        span: Span::new(4, 8),
                        role: Role::Reference,
                        outcome: Outcome::Ambiguous {
                            candidates: Candidates::new(vec![
                                Target::Entity(old_to_new[0]),
                                Target::Entity(old_to_new[2]),
                            ])
                            .unwrap(),
                            kind: AmbiguityKind::Competing,
                        },
                        route: None,
                    },
                ],
                sites: vec![Site {
                    entity: old_to_new[0],
                    name: Span::new(6, 11),
                    extent: Span::new(0, 20),
                    body: None,
                }],
            }],
            entities,
            outside: Vec::new(),
            relations: Vec::new(),
            losses: Vec::new(),
            diagnostics: Vec::new(),
        };
        snap.canonicalize();
        snap
    }

    #[test]
    fn keys_and_serialized_results_agree_across_allocation_orders() {
        let one = snapshot(&[0, 1, 2]);
        let two = snapshot(&[2, 0, 1]);
        let three = snapshot(&[1, 2, 0]);
        assert_eq!(one, two);
        assert_eq!(two, three);
        let one_json = serde_json::to_string(&one).unwrap();
        let two_json = serde_json::to_string(&two).unwrap();
        assert_eq!(one_json, two_json);
        let keys: Vec<String> = one
            .entities
            .iter()
            .map(|e| serde_json::to_string(&e.key).unwrap())
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        assert!(keys.iter().all(|k| !k.contains("EntityId")));
    }

    #[test]
    fn a_code_serializes_as_its_text() {
        let code: Code = "receiver-unknown".into();
        assert_eq!(
            serde_json::to_string(&code).unwrap(),
            "\"receiver-unknown\""
        );
        let back: Code = serde_json::from_str("\"cyclic\"").unwrap();
        assert_eq!(back.as_str(), "cyclic");
    }
}
