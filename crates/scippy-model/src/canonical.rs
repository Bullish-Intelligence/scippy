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
use crate::records::{AmbiguityKind, AnalysisDiagnostic, OutlineRecord};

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

/// The digests of a declaration or a section. Each part is present only when the pack gave it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Digests {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_tokens: Option<u32>,
}

/// The evidence of a declaration that finds its entity again after an edit, a move, or a
/// rename. The store reads it. It is not part of the entity key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declaration {
    /// The file that declares the entity.
    pub file: FileIx,
    /// The display names of the enclosing declarations, from the outermost to the innermost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub container: Vec<String>,
    /// The symbol of the function or method that holds a parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The record of a document, a section, or a block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<OutlineRecord>,
}

/// One named entity of the fact set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entity {
    pub key: EntityKey,
    pub kind: Kind,
    pub name: String,
    /// The symbol string of the entity. `None` for a local entity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Present when the pack gave a declaration record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration: Option<Declaration>,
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
    /// the order in which an allocation produced them. Every index that names a file, an entity,
    /// or an outside entity follows its value.
    pub fn canonicalize(&mut self) {
        self.units.sort();

        let order = sorted_order(&self.files, |a, b| a.path.cmp(&b.path));
        let file_at = inverse(&order);
        reorder(&mut self.files, &order);
        let file = |ix: FileIx| {
            file_at
                .get(ix.0 as usize)
                .map_or(ix, |new| FileIx(*new as u32))
        };
        for entity in &mut self.entities {
            if let Some(declaration) = &mut entity.declaration {
                declaration.file = file(declaration.file);
            }
        }

        let order = sorted_order(&self.outside, |a, b| {
            (&a.key, &a.name, &a.kind).cmp(&(&b.key, &b.name, &b.kind))
        });
        let outside_at = inverse(&order);
        reorder(&mut self.outside, &order);

        let order = sorted_order(&self.entities, |a, b| {
            let at = |e: &Entity| e.declaration.as_ref().map(|d| d.file);
            (&a.key, &a.symbol, at(a), &a.name, &a.kind, &a.digests).cmp(&(
                &b.key,
                &b.symbol,
                at(b),
                &b.name,
                &b.kind,
                &b.digests,
            ))
        });
        let remap = Remap {
            entity: inverse(&order),
            outside: outside_at,
        };
        reorder(&mut self.entities, &order);
        for entity in &mut self.entities {
            entity.container = entity.container.map(|id| remap.entity(id));
        }

        for facts in &mut self.files {
            for site in &mut facts.sites {
                site.entity = remap.entity(site.entity);
            }
            for reference in &mut facts.references {
                remap.outcome(&mut reference.outcome);
            }
            facts.references.sort_by(|a, b| {
                (a.span, a.role, &a.route)
                    .cmp(&(b.span, b.role, &b.route))
                    .then_with(|| outcome_order(&a.outcome, &b.outcome))
            });
            facts
                .sites
                .sort_by_key(|s| (s.name, s.entity, s.extent, s.body));
        }
        for relation in &mut self.relations {
            match &mut relation.from {
                RelationEnd::Entity(id) => *id = remap.entity(*id),
                RelationEnd::Outside(id) => *id = remap.outside(*id),
                RelationEnd::File(ix) => *ix = file(*ix),
            }
            if let Some((ix, _)) = &mut relation.at {
                *ix = file(*ix);
            }
            remap.outcome(&mut relation.to);
        }
        self.relations.sort_by(|a, b| {
            (&a.kind, a.from, &a.at, &a.state)
                .cmp(&(&b.kind, b.from, &b.at, &b.state))
                .then_with(|| outcome_order(&a.to, &b.to))
        });
        self.losses.sort();
        self.losses.dedup();
    }
}

/// The old indexes of `items` in sorted order.
fn sorted_order<T>(items: &[T], cmp: impl Fn(&T, &T) -> std::cmp::Ordering) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|a, b| cmp(&items[*a], &items[*b]));
    order
}

/// For each old index, the new index.
fn inverse(order: &[usize]) -> Vec<usize> {
    let mut out = vec![0; order.len()];
    for (new, old) in order.iter().enumerate() {
        out[*old] = new;
    }
    out
}

fn reorder<T>(items: &mut Vec<T>, order: &[usize]) {
    let mut slots: Vec<Option<T>> = std::mem::take(items).into_iter().map(Some).collect();
    items.extend(order.iter().filter_map(|i| slots[*i].take()));
}

/// The new index of each entity and outside entity.
struct Remap {
    entity: Vec<usize>,
    outside: Vec<usize>,
}

impl Remap {
    fn entity(&self, id: EntityId) -> EntityId {
        self.entity
            .get(id.0 as usize)
            .map_or(id, |new| EntityId(*new as u32))
    }

    fn outside(&self, id: OutsideId) -> OutsideId {
        self.outside
            .get(id.0 as usize)
            .map_or(id, |new| OutsideId(*new as u32))
    }

    fn target(&self, target: &Target) -> Target {
        match target {
            Target::Entity(id) => Target::Entity(self.entity(*id)),
            Target::Outside(id) => Target::Outside(self.outside(*id)),
        }
    }

    fn outcome(&self, outcome: &mut Outcome) {
        match outcome {
            Outcome::Resolved(target) => *target = self.target(target),
            Outcome::Ambiguous { candidates, .. } => {
                let mut targets: Vec<Target> = candidates.iter().map(|t| self.target(t)).collect();
                targets.sort_by_key(target_order);
                if let Ok(sorted) = Candidates::new(targets) {
                    *candidates = sorted;
                }
            }
            Outcome::Unresolved { .. } => {}
        }
    }
}

fn target_order(target: &Target) -> (u8, u32) {
    match target {
        Target::Entity(id) => (0, id.0),
        Target::Outside(id) => (1, id.0),
    }
}

/// A total order of outcomes whose ids are canonical.
fn outcome_order(a: &Outcome, b: &Outcome) -> std::cmp::Ordering {
    fn parts(o: &Outcome) -> (u8, Vec<(u8, u32)>, &str, bool) {
        match o {
            Outcome::Resolved(t) => (0, vec![target_order(t)], "", false),
            Outcome::Ambiguous { candidates, kind } => (
                1,
                candidates.iter().map(target_order).collect(),
                "",
                matches!(kind, AmbiguityKind::Union),
            ),
            Outcome::Unresolved { reason, exact } => (2, Vec::new(), reason.as_str(), *exact),
        }
    }
    parts(a).cmp(&parts(b))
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
                symbol: None,
                declaration: None,
                digests: None,
                family: "code".into(),
            },
            Entity {
                key: key("a.py", &["alpha"], "method", "method"),
                kind: Kind::new(BaseKind::Method),
                name: "method".into(),
                container: Some(EntityId(0)),
                symbol: None,
                declaration: None,
                digests: Some(Digests {
                    signature: Some("0001".into()),
                    body: Some("0002".into()),
                    body_tokens: Some(3),
                }),
                family: "code".into(),
            },
            Entity {
                key: key("b.py", &[], "beta", "term"),
                kind: Kind::new(BaseKind::Function),
                name: "beta".into(),
                container: None,
                symbol: None,
                declaration: None,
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

    /// The place of each item of a list after a shuffle that depends only on `seed`.
    fn shuffle(len: usize, seed: &mut u64) -> Vec<usize> {
        let mut order: Vec<usize> = (0..len).collect();
        for i in (1..len).rev() {
            *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            order.swap(i, (*seed >> 33) as usize % (i + 1));
        }
        order
    }

    fn file(path: &str, status: FileStatus) -> FileFacts {
        FileFacts {
            path: ProjectRelativePath::new(path).unwrap(),
            pack: None,
            status,
            sha256: None,
            source: None,
            stale: false,
            references: Vec::new(),
            sites: Vec::new(),
        }
    }

    /// A snapshot whose files, entities, outside entities, and relations are allocated in a
    /// shuffled order.
    fn shuffled(seed: u64) -> Snapshot {
        let mut seed = seed;
        let indexed = FileStatus::Indexed {
            repaired: false,
            partial: false,
        };
        let paths = ["d.py", "a.py", "c.py", "b.py"];
        let names = ["delta", "alpha", "echo", "bravo", "charlie"];
        let outsides = ["len", "abs"];
        // `order[new] = old`, and `at[old] = new`.
        let file_order = shuffle(paths.len(), &mut seed);
        let entity_order = shuffle(names.len(), &mut seed);
        let outside_order = shuffle(outsides.len(), &mut seed);
        let (file_at, entity_at, outside_at) = (
            inverse(&file_order),
            inverse(&entity_order),
            inverse(&outside_order),
        );
        let fx = |old: usize| FileIx(file_at[old] as u32);
        let ex = |old: usize| EntityId(entity_at[old] as u32);
        let ox = |old: usize| OutsideId(outside_at[old] as u32);
        let either = |a: Target, b: Target| Outcome::Ambiguous {
            candidates: Candidates::new(if a_first(seed) {
                vec![a, b]
            } else {
                vec![b, a]
            })
            .unwrap(),
            kind: AmbiguityKind::Competing,
        };

        let mut files: Vec<FileFacts> = file_order
            .iter()
            .map(|old| {
                let status = if *old == 2 {
                    FileStatus::Lost(LossReason::FileTooLarge)
                } else {
                    indexed.clone()
                };
                file(paths[*old], status)
            })
            .collect();
        // The entity `old` is declared in the file `old % 2`, inside the entity `old - 1`.
        let entities = entity_order
            .iter()
            .map(|old| Entity {
                key: key(paths[old % 2], &[], names[*old], "term"),
                kind: Kind::new(BaseKind::Function),
                name: names[*old].into(),
                symbol: Some(format!("symbol {}", names[*old])),
                declaration: Some(Declaration {
                    file: fx(old % 2),
                    container: Vec::new(),
                    parent: None,
                    outline: None,
                }),
                container: old.checked_sub(1).map(ex),
                digests: None,
                family: "code".into(),
            })
            .collect();
        for old in [0, 1] {
            let facts = &mut files[file_at[old]];
            facts.sites = (0..names.len())
                .filter(|e| e % 2 == old)
                .map(|e| Site {
                    entity: ex(e),
                    name: Span::new(e as u32 * 10, e as u32 * 10 + 3),
                    extent: Span::new(e as u32 * 10, e as u32 * 10 + 9),
                    body: None,
                })
                .collect();
            facts.references = vec![
                Reference {
                    span: Span::new(100, 103),
                    role: Role::Reference,
                    outcome: Outcome::Resolved(Target::Entity(ex(old + 2))),
                    route: None,
                },
                Reference {
                    span: Span::new(110, 113),
                    role: Role::Reference,
                    outcome: either(Target::Entity(ex(old)), Target::Outside(ox(old))),
                    route: None,
                },
                Reference {
                    span: Span::new(120, 123),
                    role: Role::Reference,
                    outcome: either(Target::Outside(ox(0)), Target::Outside(ox(1))),
                    route: None,
                },
            ];
        }
        let relations = [
            Relation {
                kind: RelationKind::Inherits,
                from: RelationEnd::Entity(ex(4)),
                to: Outcome::Resolved(Target::Outside(ox(1))),
                at: Some((fx(1), Span::new(1, 2))),
                state: None,
            },
            Relation {
                kind: RelationKind::Link,
                from: RelationEnd::File(fx(3)),
                to: Outcome::Resolved(Target::Entity(ex(2))),
                at: Some((fx(3), Span::new(5, 6))),
                state: None,
            },
            Relation {
                kind: RelationKind::Link,
                from: RelationEnd::File(fx(2)),
                to: either(Target::Entity(ex(3)), Target::Entity(ex(1))),
                at: None,
                state: None,
            },
            Relation {
                kind: RelationKind::Overrides,
                from: RelationEnd::Outside(ox(0)),
                to: Outcome::Resolved(Target::Entity(ex(0))),
                at: None,
                state: None,
            },
        ];
        let relation_order = shuffle(relations.len(), &mut seed);
        Snapshot {
            run: RunInfo {
                tool_version: "t".into(),
                project_root: "/p".into(),
                options: String::new(),
            },
            units: Vec::new(),
            files,
            entities,
            outside: outside_order
                .iter()
                .map(|old| OutsideEntity {
                    key: outsides[*old].into(),
                    kind: Kind::new(BaseKind::Function),
                    name: outsides[*old].into(),
                })
                .collect(),
            relations: relation_order
                .iter()
                .map(|i| relations[*i].clone())
                .collect(),
            losses: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn a_first(seed: u64) -> bool {
        seed >> 40 & 1 == 0
    }

    /// Every fact of a snapshot, with a name in place of each index, in an order of its own.
    fn facts(s: &Snapshot) -> Vec<String> {
        let path = |ix: FileIx| s.files[ix.0 as usize].path.to_string();
        let entity = |id: EntityId| s.entities[id.0 as usize].name.clone();
        let outside = |id: OutsideId| format!("outside {}", s.outside[id.0 as usize].name);
        let target = |t: &Target| match t {
            Target::Entity(id) => entity(*id),
            Target::Outside(id) => outside(*id),
        };
        let outcome = |o: &Outcome| match o {
            Outcome::Resolved(t) => target(t),
            Outcome::Ambiguous { candidates, .. } => {
                let mut names: Vec<String> = candidates.as_slice().iter().map(target).collect();
                names.sort();
                names.join(" or ")
            }
            Outcome::Unresolved { reason, .. } => reason.to_string(),
        };
        let mut out = Vec::new();
        for e in &s.entities {
            out.push(format!(
                "entity {} in {:?} of {}",
                e.name,
                e.container.map(entity),
                path(e.declaration.as_ref().unwrap().file)
            ));
        }
        for f in &s.files {
            out.push(format!("file {} {:?}", f.path, f.status));
            for site in &f.sites {
                out.push(format!(
                    "site {} {:?} {}",
                    f.path,
                    site.name,
                    entity(site.entity)
                ));
            }
            for r in &f.references {
                out.push(format!(
                    "reference {} {:?} {}",
                    f.path,
                    r.span,
                    outcome(&r.outcome)
                ));
            }
        }
        for r in &s.relations {
            let from = match r.from {
                RelationEnd::Entity(id) => entity(id),
                RelationEnd::Outside(id) => outside(id),
                RelationEnd::File(ix) => path(ix),
            };
            let at = r.at.map(|(ix, span)| (path(ix), span));
            out.push(format!(
                "relation {:?} {from} {} {at:?}",
                r.kind,
                outcome(&r.to)
            ));
        }
        out.sort();
        out
    }

    #[test]
    fn every_index_follows_its_value_in_every_allocation_order() {
        let mut first: Option<Snapshot> = None;
        for seed in 0..500 {
            let mut snapshot = shuffled(seed);
            let before = facts(&snapshot);
            snapshot.canonicalize();
            assert_eq!(facts(&snapshot), before, "seed {seed}");
            match &first {
                Some(first) => assert_eq!(&snapshot, first, "seed {seed}"),
                None => first = Some(snapshot),
            }
        }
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
