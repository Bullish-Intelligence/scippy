//! The canonical fact set: one typed result of a run, and the stable keys of its entities.
//!
//! Every projection (the store, the SCIP export, the report) reads this value. A reference
//! carries a local entity id or outside id from the kernel to every projection: nothing is
//! flattened to a span and joined back. Persisted keys hold the stable unit origin, the
//! structural container path, and the namespace, name and optional structural discriminator of
//! the entity. Run-local ids never enter a key.

use std::cmp::Reverse;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::candidates::Candidates;
use crate::kind::{DeclKind, ReferenceKind};
use crate::loss::{InputLoss, LossReason, input_complete};
use crate::path::ProjectRelativePath;
use crate::records::{AmbiguityKind, AnalysisDiagnostic, AnalysisInput, Outcome, OutlineRecord};
use crate::root::RootMode;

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
    /// The symbol string of the entity. A `local N` symbol is unique inside its file only.
    pub symbol: String,
    /// The file that declares the entity.
    pub file: FileIx,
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

impl Entity {
    /// The symbol is a `local N` symbol: it means nothing outside its file.
    pub fn is_local(&self) -> bool {
        self.symbol.starts_with("local ")
    }
}

/// An entity that no file of the project declares: a builtin, an external module, or a virtual
/// symbol such as a tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideEntity {
    /// The symbol string.
    pub key: String,
    /// The kind. It has no label when no record describes the entity.
    pub kind: Kind,
    /// The name. It is empty when no record describes the entity.
    pub name: String,
}

/// A definition site of an entity inside one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub entity: EntityId,
    /// The kind of the declaration at the site. It describes the syntax of the site: an
    /// assignment site of a method is a `variable` or a `field`.
    pub kind: DeclKind,
    /// The span of the declared identifier.
    pub name: Span,
    /// The span that a summary of the site covers.
    pub extent: Span,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Span>,
    /// The index, in the sites of the file, of the innermost site that holds this one. It is
    /// `None` for a module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<u32>,
}

/// What a reference names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Target {
    Entity(EntityId),
    Outside(OutsideId),
}

/// How a reference uses its target.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ReferenceUse {
    /// The reference stands at a place that also defines its target, so it is no dependency.
    Definition,
    Embed,
    Import,
    Link,
    #[default]
    Use,
}

impl ReferenceUse {
    pub fn is_use(&self) -> bool {
        *self == Self::Use
    }

    /// The stable text.
    pub fn code(self) -> &'static str {
        match self {
            Self::Definition => "definition",
            Self::Embed => "embed",
            Self::Import => "import",
            Self::Link => "link",
            Self::Use => "use",
        }
    }
}

/// One reference in one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    pub span: Span,
    #[serde(rename = "use", default, skip_serializing_if = "ReferenceUse::is_use")]
    pub usage: ReferenceUse,
    /// How the reference names its target in the source, when the pack tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ReferenceKind>,
    pub outcome: Outcome<Target>,
}

/// The kind of an edge. The order is the order of the texts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Alias,
    Embed,
    Import,
    Inheritance,
    Link,
    Override,
}

impl EdgeKind {
    pub const ALL: [Self; 6] = [
        Self::Alias,
        Self::Embed,
        Self::Import,
        Self::Inheritance,
        Self::Link,
        Self::Override,
    ];

    /// The stable text.
    pub fn code(self) -> &'static str {
        match self {
            Self::Alias => "alias",
            Self::Embed => "embed",
            Self::Import => "import",
            Self::Inheritance => "inheritance",
            Self::Link => "link",
            Self::Override => "override",
        }
    }

    /// The kind with this stable text, or `None` for an unknown text.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }
}

/// What a link or an embed says besides its target.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Link {
    /// The kind of link in the language of the pack, such as `wikilink`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `resolved`, `missing`, `ambiguous`, or `skipped-target`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// `resolved`, `missing`, or `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_state: Option<String>,
    /// The heading or the block that the link names, when it resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Target>,
}

/// A typed edge from a file, or from an entity in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub kind: EdgeKind,
    /// The file that holds the source of the edge.
    pub file: FileIx,
    /// The place of the edge in the file. An edge between two declarations has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// The entity that the edge starts from. `None` for an edge of the file itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Target>,
    pub to: Outcome<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
}

/// What the run did with one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    Indexed,
    /// The file has no facts, or the facts of an empty document.
    Lost(LossReason),
}

impl FileStatus {
    /// The stable text: `indexed`, `skipped`, `failed`, or `shadowed`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Indexed => "indexed",
            Self::Lost(reason) => reason.file_status(),
        }
    }

    /// The code of the reason of a lost file.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Indexed => None,
            Self::Lost(reason) => Some(reason.code()),
        }
    }
}

/// The facts of one accepted file: its status and its references and sites.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFacts {
    pub path: ProjectRelativePath,
    pub status: FileStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    /// The language of the file, when a pack set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// The path that the run read, when the file lies outside the project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The file on disk differed from the indexed content at the end of the run. The facts
    /// come from the indexed content. The file is not lost.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    /// The definition sites, in a fixed order: by extent start, extent end (longest first),
    /// name, kind, and symbol.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<Site>,
}

/// The identity and options of one run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInfo {
    pub tool_version: String,
    pub project_root: String,
    /// The settings of the run that change the analysis, as text with a fixed order.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub options: String,
    /// Which roots the run read.
    #[serde(default)]
    pub root_mode: RootMode,
    /// The virtual folders of the extra roots, sorted. The project root is not in the list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shards: Vec<String>,
    /// The support files that the run read, such as `pyproject.toml`, sorted by path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<AnalysisInput>,
}

/// The one canonical result of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub run: RunInfo,
    pub files: Vec<FileFacts>,
    pub entities: Vec<Entity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside: Vec<OutsideEntity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub losses: Vec<InputLoss>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<AnalysisDiagnostic>,
}

impl Snapshot {
    /// False when the run lost input. A shadowed file and a stopped search do not change it.
    pub fn input_complete(&self) -> bool {
        input_complete(&self.losses)
    }

    /// False when a reference search stopped at a limit, or when a reference needs the order of
    /// a class that has none.
    pub fn analysis_exact(&self) -> bool {
        !self
            .files
            .iter()
            .flat_map(|file| &file.references)
            .any(|r| r.outcome.is_inexact() || r.outcome.is_unordered())
    }

    /// Put the facts in their canonical order. The order depends only on the values, never on
    /// the order in which an allocation produced them. Every index that names a file, an entity,
    /// or an outside entity follows its value.
    pub fn canonicalize(&mut self) {
        let order = sorted_order(&self.files, |a, b| a.path.cmp(&b.path));
        let file_at = inverse(&order);
        reorder(&mut self.files, &order);
        let file = |ix: FileIx| {
            file_at
                .get(ix.0 as usize)
                .map_or(ix, |new| FileIx(*new as u32))
        };
        for entity in &mut self.entities {
            entity.file = file(entity.file);
        }

        let order = sorted_order(&self.outside, |a, b| {
            (&a.key, &a.name, &a.kind).cmp(&(&b.key, &b.name, &b.kind))
        });
        let outside_at = inverse(&order);
        reorder(&mut self.outside, &order);

        let order = sorted_order(&self.entities, |a, b| {
            (&a.key, &a.symbol, a.file, &a.name, &a.kind, &a.digests)
                .cmp(&(&b.key, &b.symbol, b.file, &b.name, &b.kind, &b.digests))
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
                (a.span, a.usage)
                    .cmp(&(b.span, b.usage))
                    .then_with(|| outcome_order(&a.outcome, &b.outcome))
            });
            let entities = &self.entities;
            let order = sorted_order(&facts.sites, |a, b| {
                let at = |s: &Site| (s.extent.start, Reverse(s.extent.end), s.name, s.kind.code());
                let symbol = |s: &Site| entities.get(s.entity.0 as usize).map(|e| &e.symbol);
                at(a).cmp(&at(b)).then_with(|| symbol(a).cmp(&symbol(b)))
            });
            let site_at = inverse(&order);
            reorder(&mut facts.sites, &order);
            for site in &mut facts.sites {
                site.container = site
                    .container
                    .and_then(|c| site_at.get(c as usize).map(|new| *new as u32));
            }
        }
        for edge in &mut self.edges {
            edge.file = file(edge.file);
            edge.from = edge.from.map(|target| remap.target(target));
            remap.outcome(&mut edge.to);
            if let Some(link) = &mut edge.link {
                link.anchor = link.anchor.map(|target| remap.target(target));
            }
        }
        self.edges.sort_by(|a, b| {
            (a.file, a.span, a.kind, a.from)
                .cmp(&(b.file, b.span, b.kind, b.from))
                .then_with(|| outcome_order(&a.to, &b.to))
                .then_with(|| a.link.cmp(&b.link))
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

    fn target(&self, target: Target) -> Target {
        match target {
            Target::Entity(id) => Target::Entity(self.entity(id)),
            Target::Outside(id) => Target::Outside(self.outside(id)),
        }
    }

    fn outcome(&self, outcome: &mut Outcome<Target>) {
        *outcome = outcome.map(|target| self.target(*target));
        if let Outcome::Ambiguous { candidates, .. } = outcome {
            let mut sorted = candidates.to_vec();
            sorted.sort();
            if let Ok(sorted) = Candidates::new(sorted) {
                *candidates = sorted;
            }
        }
    }
}

/// A total order of outcomes whose ids are canonical.
fn outcome_order(a: &Outcome<Target>, b: &Outcome<Target>) -> std::cmp::Ordering {
    fn parts(o: &Outcome<Target>) -> (&str, &[Target], Option<Target>, &str, bool, bool) {
        let (text, union) = match o {
            Outcome::Resolved { limit, .. } => (limit.map_or("", |l| l.code()), false),
            Outcome::Ambiguous { kind, .. } => ("", *kind == AmbiguityKind::Union),
            Outcome::Unresolved { reason } => (reason.as_str(), false),
            Outcome::Bounded { bound } => (bound.code(), false),
        };
        (
            o.code(),
            o.candidates(),
            o.target().copied(),
            text,
            union,
            o.is_unordered(),
        )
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
                symbol: "alpha".into(),
                file: FileIx(0),
                declaration: None,
                digests: None,
                family: "code".into(),
            },
            Entity {
                key: key("a.py", &["alpha"], "method", "method"),
                kind: Kind::new(BaseKind::Method),
                name: "method".into(),
                container: Some(EntityId(0)),
                symbol: String::new(),
                file: FileIx(0),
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
                symbol: String::new(),
                file: FileIx(0),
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
                ..RunInfo::default()
            },
            files: vec![FileFacts {
                references: vec![
                    Reference {
                        span: Span::new(0, 3),
                        usage: ReferenceUse::Import,
                        kind: None,
                        outcome: Outcome::resolved(Target::Entity(old_to_new[1])),
                    },
                    Reference {
                        span: Span::new(4, 8),
                        usage: ReferenceUse::Use,
                        kind: None,
                        outcome: Outcome::Ambiguous {
                            candidates: Candidates::new(vec![
                                Target::Entity(old_to_new[0]),
                                Target::Entity(old_to_new[2]),
                            ])
                            .unwrap(),
                            kind: AmbiguityKind::Competing,
                            unordered: false,
                        },
                    },
                ],
                sites: vec![Site {
                    entity: old_to_new[0],
                    kind: DeclKind::Class,
                    name: Span::new(6, 11),
                    extent: Span::new(0, 20),
                    body: None,
                    container: None,
                }],
                ..file("a.py", FileStatus::Indexed)
            }],
            entities,
            outside: Vec::new(),
            edges: Vec::new(),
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
            status,
            pack: None,
            language: None,
            real_path: None,
            sha256: None,
            size: None,
            stale: false,
            references: Vec::new(),
            sites: Vec::new(),
        }
    }

    /// A snapshot whose files, entities, outside entities, sites, and edges are allocated in a
    /// shuffled order.
    fn shuffled(seed: u64) -> Snapshot {
        let mut seed = seed;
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
        let first = a_first(seed);
        let either = |a: Target, b: Target| Outcome::Ambiguous {
            candidates: Candidates::new(if first { vec![a, b] } else { vec![b, a] }).unwrap(),
            kind: AmbiguityKind::Competing,
            unordered: false,
        };

        let mut files: Vec<FileFacts> = file_order
            .iter()
            .map(|old| {
                let status = if *old == 2 {
                    FileStatus::Lost(LossReason::FileTooLarge)
                } else {
                    FileStatus::Indexed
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
                symbol: format!("symbol {}", names[*old]),
                file: fx(old % 2),
                declaration: None,
                container: old.checked_sub(1).map(ex),
                digests: None,
                family: "code".into(),
            })
            .collect();
        for old in [0, 1] {
            let facts = &mut files[file_at[old]];
            // The first site holds the others. Their place in the list depends on the seed.
            let declared: Vec<usize> = (0..names.len()).filter(|e| e % 2 == old).collect();
            let site_order = shuffle(declared.len(), &mut seed);
            let holder = inverse(&site_order)[0] as u32;
            facts.sites = site_order
                .iter()
                .map(|i| (*i, declared[*i]))
                .map(|(i, e)| Site {
                    entity: ex(e),
                    kind: DeclKind::Function,
                    name: Span::new(e as u32 * 10, e as u32 * 10 + 3),
                    extent: Span::new(e as u32 * 10, if i == 0 { 99 } else { e as u32 * 10 + 9 }),
                    body: None,
                    container: (i > 0).then_some(holder),
                })
                .collect();
            facts.references = vec![
                Reference {
                    span: Span::new(100, 103),
                    usage: ReferenceUse::Use,
                    kind: None,
                    outcome: Outcome::resolved(Target::Entity(ex(old + 2))),
                },
                Reference {
                    span: Span::new(110, 113),
                    usage: ReferenceUse::Use,
                    kind: None,
                    outcome: either(Target::Entity(ex(old)), Target::Outside(ox(old))),
                },
                Reference {
                    span: Span::new(120, 123),
                    usage: ReferenceUse::Use,
                    kind: None,
                    outcome: either(Target::Outside(ox(0)), Target::Outside(ox(1))),
                },
            ];
        }
        let edges = [
            Edge {
                kind: EdgeKind::Inheritance,
                file: fx(1),
                span: Some(Span::new(1, 2)),
                from: Some(Target::Entity(ex(4))),
                to: Outcome::resolved(Target::Outside(ox(1))),
                link: None,
            },
            Edge {
                kind: EdgeKind::Link,
                file: fx(3),
                span: Some(Span::new(5, 6)),
                from: None,
                to: Outcome::resolved(Target::Entity(ex(2))),
                link: Some(Link {
                    anchor: Some(Target::Entity(ex(3))),
                    ..Link::default()
                }),
            },
            Edge {
                kind: EdgeKind::Link,
                file: fx(2),
                span: None,
                from: None,
                to: either(Target::Entity(ex(3)), Target::Entity(ex(1))),
                link: None,
            },
            Edge {
                kind: EdgeKind::Override,
                file: fx(0),
                span: None,
                from: Some(Target::Outside(ox(0))),
                to: Outcome::resolved(Target::Entity(ex(0))),
                link: None,
            },
        ];
        let edge_order = shuffle(edges.len(), &mut seed);
        Snapshot {
            run: RunInfo {
                tool_version: "t".into(),
                project_root: "/p".into(),
                ..RunInfo::default()
            },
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
            edges: edge_order.iter().map(|i| edges[*i].clone()).collect(),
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
        let outcome = |o: &Outcome<Target>| match o {
            Outcome::Resolved { target: t, .. } => target(t),
            Outcome::Ambiguous { candidates, .. } => {
                let mut names: Vec<String> = candidates.as_slice().iter().map(target).collect();
                names.sort();
                names.join(" or ")
            }
            Outcome::Unresolved { reason } => reason.clone(),
            Outcome::Bounded { bound } => bound.code().to_owned(),
        };
        let mut out = Vec::new();
        for e in &s.entities {
            out.push(format!(
                "entity {} in {:?} of {}",
                e.name,
                e.container.map(entity),
                path(e.file)
            ));
        }
        for f in &s.files {
            out.push(format!("file {} {:?}", f.path, f.status));
            for site in &f.sites {
                let holder = site.container.map(|c| f.sites[c as usize].name);
                out.push(format!(
                    "site {} {:?} {} in {holder:?}",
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
        for e in &s.edges {
            out.push(format!(
                "edge {:?} {} {:?} {:?} {} {:?}",
                e.kind,
                path(e.file),
                e.span,
                e.from.as_ref().map(target),
                outcome(&e.to),
                e.link.as_ref().map(|l| l.anchor.as_ref().map(target)),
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
