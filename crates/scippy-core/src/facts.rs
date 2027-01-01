//! The facts of a run, from the outputs of the packs.
//!
//! A pack names a declaration by its position. Each document first gets the entities of its
//! declarations, so a position gives an entity. Then every reference gets its outcome, and the
//! links find their targets among the documents of every pack.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use scippy_engine::Site;
use scippy_model::{
    AmbiguityKind, Candidates, Diagnostic, Digests, Edge, EdgeKind, Entity, EntityId, FileFacts,
    FileIx, IdentityFamily, Link, Outcome, OutsideEntity, OutsideId, Package, PathProbe,
    ProjectRelativePath, Reference, ReferenceKind, ReferenceUse, Severity, Span, Stage, SymbolId,
    Target, sha256_hex,
};

use crate::declare::{Declared, Declarer, entity_kind};
use crate::error::ScippyError;
use crate::hierarchy::Hierarchy;
use crate::language::{
    LanguagePack, LinkPlace, PackDocument, PackOutput, PackTarget, ProjectModel,
};
use crate::links::{LinkTarget, LinkedDocument, Links};
use crate::project::ProjectFile;

/// The link names a file or a folder that exists, and no pack indexes it.
const NOT_INDEXED: &str = "not-indexed";
/// The targets of the reference exist, but another document declares them for itself only.
const NOT_ADDRESSABLE: &str = "not-addressable";
/// The reference names a module that has no name.
const NO_DECLARATION: &str = "no-declaration";
/// The pack gives neither a target nor a reason.
const NO_PATH: &str = "no-path";

/// A document of a pack, with its entities.
struct Placed {
    /// `None` for a mirror: no file of the project.
    file: Option<FileIx>,
    document: PackDocument,
    module: Option<EntityId>,
    /// `None` for a declaration of a mirror that stands for nothing.
    declarations: Vec<Option<EntityId>>,
}

/// The documents of one pack.
struct Unit {
    documents: Vec<Placed>,
    outside: Vec<Option<OutsideEntity>>,
}

/// The facts of a run while they grow.
#[derive(Default)]
pub(crate) struct Facts {
    pub files: Vec<FileFacts>,
    pub entities: Vec<Entity>,
    pub outside: Vec<OutsideEntity>,
    pub edges: Vec<Edge>,
    pub diagnostics: Vec<Diagnostic>,
    /// The paths that the links only looked for.
    pub probes: Vec<PathProbe>,
    texts: HashMap<FileIx, Arc<str>>,
    /// The entity of each global symbol, with the unit of the document that declares it: the
    /// pack and the first document.
    symbols: HashMap<String, (EntityId, Option<(usize, usize)>)>,
    outside_ids: HashMap<String, OutsideId>,
    hierarchy: Hierarchy,
    units: Vec<Unit>,
    /// The digests of each entity whose files declare it with different content.
    variants: HashMap<EntityId, BTreeSet<Digests>>,
}

/// What the references at one place give together.
#[derive(Default)]
struct Merged<'p> {
    targets: Vec<&'p PackTarget>,
    reason: Option<&'static str>,
    kind: Option<ReferenceKind>,
    import: bool,
    /// A reference at the place names targets that compete.
    competing: bool,
    unordered: bool,
    supertype_of: Option<usize>,
    implementer: Option<(usize, usize)>,
    beside_declaration: bool,
}

impl Facts {
    /// Declare the documents of a pack. `files` maps the path of each source to its file, and the
    /// file has its row and its text already.
    pub fn add_pack(
        &mut self,
        pack: &dyn LanguagePack,
        model: &dyn ProjectModel,
        package: &Package,
        output: PackOutput,
        files: &HashMap<ProjectRelativePath, FileIx>,
    ) -> Result<(), ScippyError> {
        let declarer = Declarer {
            model,
            package,
            pack: pack.id(),
            family: match pack.identity_family() {
                IdentityFamily::Code => "code".into(),
                IdentityFamily::Notes => "notes".into(),
            },
        };
        let mut declared = Vec::with_capacity(output.documents.len());
        for (at, document) in output.documents.iter().enumerate() {
            declared.push(match document.mirror {
                Some(_) => None,
                None => {
                    let file = files[&document.path];
                    let size = self.texts[&file].len() as u32;
                    Some((file, declarer.declare(file, &output.documents, at, size)?))
                }
            });
        }
        let mirrored = self.sites(&output.documents);
        let mut documents = Vec::with_capacity(declared.len());
        let mut methods = Vec::new();
        for (document, declared) in output.documents.into_iter().zip(declared) {
            match declared {
                Some((file, declared)) => {
                    methods.push(declared.methods.clone());
                    documents.push(self.place(file, document, declared)?);
                }
                None => {
                    methods.push(Default::default());
                    documents.push(stand_for(document, &mirrored));
                }
            }
        }
        for (id, variants) in std::mem::take(&mut self.variants) {
            self.entities[id.0 as usize].digests = Some(combined(&variants));
        }
        // A class can stand in a later document, so the methods come after every document.
        for (document, methods) in methods.into_iter().enumerate() {
            for ((class_document, class), method) in methods {
                let class = documents[class_document].declarations[class];
                let method = documents[document].declarations[method];
                if let (Some(class), Some(method)) = (class, method) {
                    let name = &self.entities[method.0 as usize].name;
                    self.hierarchy.add_method(class, name, method);
                }
            }
        }
        let mut outside = Vec::with_capacity(output.outside.len());
        for identity in output.outside {
            outside.push(
                match SymbolId::global(&identity.package, &identity.descriptors) {
                    Ok(symbol) => Some(OutsideEntity {
                        key: symbol.as_str().to_owned(),
                        kind: entity_kind(identity.kind),
                        name: identity.display_name,
                    }),
                    Err(error) => {
                        self.diagnostics.push(Diagnostic {
                            severity: Severity::Warning,
                            stage: Stage::Identity,
                            file: None,
                            range: None,
                            code: "external-symbol-invalid",
                            message: error.to_string(),
                        });
                        None
                    }
                },
            );
        }
        self.units.push(Unit { documents, outside });
        Ok(())
    }

    /// The entity of each declaration of an earlier pack that a mirror stands for.
    fn sites(&self, documents: &[PackDocument]) -> HashMap<(ProjectRelativePath, u32), EntityId> {
        let wanted: BTreeSet<(&ProjectRelativePath, u32)> = documents
            .iter()
            .filter_map(|d| d.mirror.as_ref())
            .flat_map(|m| m.module.iter().chain(m.names.values()))
            .map(|site| (&site.path, site.at))
            .collect();
        let mut found = HashMap::new();
        if wanted.is_empty() {
            return found;
        }
        for placed in self.units.iter().flat_map(|u| &u.documents) {
            let path = &placed.document.path;
            let declarations = placed.document.declarations.iter();
            for (declaration, entity) in declarations.zip(&placed.declarations) {
                if let Some(entity) = entity
                    && wanted.contains(&(path, declaration.span.0))
                {
                    found.insert((path.clone(), declaration.span.0), *entity);
                }
            }
        }
        found
    }

    /// Add a file and its text.
    pub fn add_file(&mut self, file: FileFacts, text: Arc<str>) -> FileIx {
        let ix = FileIx(self.files.len() as u32);
        self.files.push(file);
        self.texts.insert(ix, text);
        ix
    }

    /// The text of each file that has one.
    pub fn texts(&self) -> BTreeMap<ProjectRelativePath, Arc<str>> {
        let path = |ix: &FileIx| self.files[ix.0 as usize].path.clone();
        self.texts
            .iter()
            .map(|(ix, text)| (path(ix), Arc::clone(text)))
            .collect()
    }

    /// Give the entities of a document their ids. A global symbol that two documents of one unit
    /// declare is one entity. Two documents of two units should never declare one; if they do,
    /// the run goes on with one entity and says so, because a project can be half-written. Two
    /// documents without units never declare one global symbol.
    fn place(
        &mut self,
        file: FileIx,
        document: PackDocument,
        declared: Declared,
    ) -> Result<Placed, ScippyError> {
        let unit = document.unit.as_ref().map(|u| (self.units.len(), u.first));
        let mut ids = Vec::with_capacity(declared.entities.len());
        let mut next = self.entities.len() as u32;
        for entity in &declared.entities {
            let found = self
                .symbols
                .get(&entity.symbol)
                .filter(|_| !entity.is_local());
            let id = match found {
                Some(&(first, of)) if unit.is_some() && of.is_some() => {
                    if of != unit {
                        self.report_shared(&entity.symbol, first, &document.path);
                    }
                    first
                }
                Some(&(first, _)) => {
                    let first = self.entities[first.0 as usize].file;
                    return Err(ScippyError::SymbolCollision {
                        detail: format!(
                            "declared in {} and in {}",
                            self.files[first.0 as usize].path, document.path
                        ),
                        symbol: entity.symbol.clone(),
                    });
                }
                None => {
                    let id = EntityId(next);
                    next += 1;
                    if !entity.is_local() {
                        self.symbols.insert(entity.symbol.clone(), (id, unit));
                    }
                    id
                }
            };
            ids.push(id);
        }
        let id = |local: EntityId| ids[local.0 as usize];
        for (local, mut entity) in (0..).map(EntityId).zip(declared.entities) {
            entity.container = entity.container.map(id);
            match self.entities.get_mut(id(local).0 as usize) {
                None => self.entities.push(entity),
                // As in one document: the declaration with digests gives the record.
                Some(have) if have.digests.is_none() && entity.digests.is_some() => {
                    have.declaration = entity.declaration;
                    have.digests = entity.digests;
                }
                Some(have) => {
                    if let (Some(first), Some(other)) = (&have.digests, entity.digests)
                        && *first != other
                    {
                        let all = self.variants.entry(id(local));
                        let all = all.or_insert_with(|| BTreeSet::from([first.clone()]));
                        all.insert(other);
                    }
                }
            }
        }
        let declarations: Vec<EntityId> = declared.declarations.into_iter().map(id).collect();
        self.files[file.0 as usize].sites = declared
            .sites
            .into_iter()
            .map(|mut site| {
                site.entity = id(site.entity);
                site
            })
            .collect();
        let declarations = declarations.into_iter().map(Some).collect();
        Ok(Placed {
            file: Some(file),
            document,
            module: declared.module.map(id),
            declarations,
        })
    }

    fn report_shared(&mut self, symbol: &str, first: EntityId, second: &ProjectRelativePath) {
        let first = self.entities[first.0 as usize].file;
        self.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage: Stage::Identity,
            file: Some(second.as_str().to_owned()),
            range: None,
            code: "symbol-shared",
            message: format!(
                "two units declare `{symbol}`, here and in {}. They are one entity",
                self.files[first.0 as usize].path
            ),
        });
    }

    /// Resolve the references and the links of every pack. Call it once, after the last pack.
    /// `files` lists every file of the project, and `written` the files that the run writes.
    pub fn resolve(&mut self, root: &Path, files: &[ProjectFile], written: &[PathBuf]) {
        let units = std::mem::take(&mut self.units);
        for unit in &units {
            for at in 0..unit.documents.len() {
                self.resolve_references(unit, at);
            }
        }
        for (method, bases) in self.hierarchy.overrides() {
            self.edges.extend(bases.into_iter().map(|base| Edge {
                kind: EdgeKind::Override,
                file: self.entities[method.0 as usize].file,
                span: None,
                from: Some(Target::Entity(method)),
                to: Outcome::resolved(Target::Entity(base)),
                link: None,
            }));
        }
        self.resolve_links(root, files, written, &units);
    }

    fn push_reference(
        &mut self,
        file: FileIx,
        (start, end): (u32, u32),
        usage: ReferenceUse,
        kind: Option<ReferenceKind>,
        outcome: Outcome<Target>,
    ) {
        let span = Span::new(start, end);
        if usage == ReferenceUse::Import {
            self.edges.push(Edge {
                kind: EdgeKind::Import,
                file,
                span: Some(span),
                from: None,
                to: outcome.clone(),
                link: None,
            });
        }
        self.files[file.0 as usize].references.push(Reference {
            span,
            usage,
            kind,
            outcome,
        });
    }

    /// Decide what each reference of a document names. References at one place merge.
    fn resolve_references(&mut self, unit: &Unit, at: usize) {
        let Placed {
            file: Some(file),
            document,
            declarations,
            ..
        } = &unit.documents[at]
        else {
            return;
        };
        // A reference at the name of a declaration names that declaration, unless the pack reads
        // something else there.
        let names: HashMap<(u32, u32), EntityId> = document
            .declarations
            .iter()
            .map(|d| d.span)
            .zip(declarations.iter().copied())
            .filter_map(|(span, entity)| Some((span, entity?)))
            .collect();
        let mut places: BTreeMap<(u32, u32), Merged> = BTreeMap::new();
        for r in &document.references {
            let merged = places.entry(r.span).or_default();
            merged.targets.extend(&r.targets);
            merged.reason = merged.reason.or(r.reason);
            merged.kind = merged.kind.or(r.kind);
            merged.import |= r.import;
            merged.competing |= !r.union;
            merged.unordered |= r.unordered;
            merged.beside_declaration |= r.beside_declaration;
            merged.supertype_of = merged.supertype_of.or(r.supertype_of);
            merged.implementer = merged.implementer.or(r.implementer);
        }
        for (span, merged) in places {
            let own = names.get(&span).filter(|_| !merged.beside_declaration);
            let targets = match own {
                Some(own) => Ok(vec![Target::Entity(*own)]),
                None => self
                    .targets(unit, at, &merged.targets)
                    .map_err(|reason| reason.or(merged.reason).unwrap_or(NO_PATH).to_owned()),
            };
            let resolved = match targets.as_deref() {
                Ok([one]) => Some(*one),
                _ => None,
            };
            if let (Some(to), Some(class)) = (resolved, merged.supertype_of)
                && let Some(class) = declarations[class]
            {
                self.add_supertype(*file, span, class, to);
            }
            if let (Some(to), Some(ty)) = (resolved, merged.implementer)
                && let Some(ty) = self.named_from(unit, at, ty)
            {
                self.add_implementation(*file, span, ty, to);
            }
            let usage = if own.is_some() {
                ReferenceUse::Definition
            } else if merged.import && resolved.is_some() && span.0 < span.1 {
                ReferenceUse::Import
            } else {
                ReferenceUse::Use
            };
            let ambiguity = if merged.competing {
                AmbiguityKind::Competing
            } else {
                AmbiguityKind::Union
            };
            let outcome = match targets {
                Ok(targets) => outcome_of(targets, ambiguity, merged.unordered),
                Err(reason) => Outcome::Unresolved { reason },
            };
            self.push_reference(*file, span, usage, merged.kind, outcome);
        }
        for (method, declaration) in document.declarations.iter().zip(declarations) {
            let base = method.implements.and_then(|b| self.named_from(unit, at, b));
            if let (Some(base), Some(declaration)) = (base, declaration)
                && !self.entities[declaration.0 as usize].is_local()
            {
                self.hierarchy.add_implementation(*declaration, base);
            }
        }
    }

    /// The entity of a declaration of the unit, when the document at `at` can name it: only the
    /// document that declares a local entity can.
    fn named_from(
        &self,
        unit: &Unit,
        at: usize,
        (document, declaration): (usize, usize),
    ) -> Option<EntityId> {
        let entity = unit.documents[document].declarations[declaration]?;
        let hidden = document != at && self.entities[entity.0 as usize].is_local();
        (!hidden).then_some(entity)
    }

    fn add_implementation(&mut self, file: FileIx, span: (u32, u32), ty: EntityId, to: Target) {
        if self.entities[ty.0 as usize].is_local() {
            return;
        }
        self.edges.push(Edge {
            kind: EdgeKind::Implementation,
            file,
            span: Some(Span::new(span.0, span.1)),
            from: Some(Target::Entity(ty)),
            to: Outcome::resolved(to),
            link: None,
        });
    }

    /// The targets of a reference, each one once. A target in the project wins over one outside.
    /// The error is the reason for no target, when the core knows it better than the pack.
    fn targets(
        &mut self,
        unit: &Unit,
        at: usize,
        named: &[&PackTarget],
    ) -> Result<Vec<Target>, Option<&'static str>> {
        let mut inside: BTreeSet<Target> = BTreeSet::new();
        let mut outside: Vec<&OutsideEntity> = Vec::new();
        let mut hidden = false;
        let mut nameless = false;
        for target in named {
            match **target {
                PackTarget::Declaration {
                    document,
                    declaration,
                } => {
                    match unit.documents[document].declarations[declaration] {
                        // Only the document that declares a local entity can name it.
                        Some(entity)
                            if document != at && self.entities[entity.0 as usize].is_local() =>
                        {
                            hidden = true;
                        }
                        Some(entity) => {
                            inside.insert(Target::Entity(entity));
                        }
                        None => nameless = true,
                    }
                }
                PackTarget::Module(document) => match unit.documents[document].module {
                    Some(module) => {
                        inside.insert(Target::Entity(module));
                    }
                    None => nameless = true,
                },
                PackTarget::Outside(entry) => outside.extend(&unit.outside[entry]),
            }
        }
        if inside.is_empty() && !hidden {
            inside = outside.into_iter().map(|o| self.outside(o)).collect();
        }
        if !inside.is_empty() {
            Ok(inside.into_iter().collect())
        } else if hidden {
            Err(Some(NOT_ADDRESSABLE))
        } else {
            Err(nameless.then_some(NO_DECLARATION))
        }
    }

    /// The target of an outside entity. A pack can declare the symbol: it then names that entity.
    fn outside(&mut self, entity: &OutsideEntity) -> Target {
        if let Some((id, _)) = self.symbols.get(&entity.key) {
            return Target::Entity(*id);
        }
        let next = OutsideId(self.outside.len() as u32);
        let id = *self
            .outside_ids
            .entry(entity.key.clone())
            .or_insert_with(|| {
                self.outside.push(entity.clone());
                next
            });
        Target::Outside(id)
    }

    fn add_supertype(&mut self, file: FileIx, span: (u32, u32), class: EntityId, to: Target) {
        if self.entities[class.0 as usize].is_local() {
            return;
        }
        self.hierarchy.add_supertype(class, to);
        self.edges.push(Edge {
            kind: EdgeKind::Inheritance,
            file,
            span: Some(Span::new(span.0, span.1)),
            from: Some(Target::Entity(class)),
            to: Outcome::resolved(to),
            link: None,
        });
    }

    fn resolve_links(
        &mut self,
        root: &Path,
        files: &[ProjectFile],
        written: &[PathBuf],
        units: &[Unit],
    ) {
        let all = units.iter().flat_map(|u| &u.documents);
        // A mirror has no file and no link.
        let mut placed: Vec<(FileIx, &Placed)> = all.filter_map(|p| Some((p.file?, p))).collect();
        if placed.iter().all(|(_, p)| p.document.links.is_empty()) {
            return;
        }
        placed.sort_by(|a, b| a.1.document.path.cmp(&b.1.document.path));
        let mut found = Vec::new();
        {
            let documents: Vec<LinkedDocument> = placed
                .iter()
                .map(|(file, p)| LinkedDocument {
                    path: p.document.path.as_str(),
                    text: &self.texts[file],
                    sites: &self.files[file.0 as usize].sites,
                    owned: p
                        .document
                        .declarations
                        .iter()
                        .zip(&p.declarations)
                        .filter(|(d, _)| d.owner.is_some())
                        .filter_map(|(_, entity)| *entity)
                        .collect(),
                    names: &p.document.names,
                })
                .collect();
            let mut links = Links::new(root, files, written, &self.entities, &documents);
            for (file, p) in &placed {
                for link in &p.document.links {
                    if let Some(target) = links.target(p.document.path.as_str(), link) {
                        found.push((*file, link, target));
                    }
                }
            }
            self.probes = links.probes();
        }
        for (file, link, target) in found {
            let outcome = match target {
                LinkTarget::Missing(reason) => Outcome::Unresolved {
                    reason: reason.to_owned(),
                },
                LinkTarget::Unindexed => Outcome::Unresolved {
                    reason: NOT_INDEXED.to_owned(),
                },
                LinkTarget::Entities(entities) => {
                    let targets = entities.into_iter().map(Target::Entity).collect();
                    outcome_of(targets, AmbiguityKind::Competing, false)
                }
            };
            let state = match outcome {
                Outcome::Resolved { .. } => "resolved",
                Outcome::Ambiguous { .. } => "ambiguous",
                Outcome::Unresolved { ref reason } if reason == NOT_INDEXED => "unindexed",
                Outcome::Unresolved { .. } => "missing",
            };
            let anchor_state = if link.place == LinkPlace::File {
                "none"
            } else {
                state
            };
            let (usage, kind) = if link.embed {
                (ReferenceUse::Embed, EdgeKind::Embed)
            } else {
                (ReferenceUse::Link, EdgeKind::Link)
            };
            self.edges.push(Edge {
                kind,
                file,
                span: Some(Span::new(link.span.0, link.span.1)),
                from: None,
                to: outcome.clone(),
                link: Some(Link {
                    kind: Some(link.style.code().to_owned()),
                    label: Some(link.label.clone()),
                    state: Some(state.to_owned()),
                    anchor_state: Some(anchor_state.to_owned()),
                }),
            });
            self.push_reference(file, link.span, usage, Some(ReferenceKind::Plain), outcome);
        }
    }
}

/// A mirror as the references see it: each declaration is the entity that it stands for.
fn stand_for(
    document: PackDocument,
    entities: &HashMap<(ProjectRelativePath, u32), EntityId>,
) -> Placed {
    let sites = document.mirror.as_ref();
    let entity = |site: &Site| entities.get(&(site.path.clone(), site.at)).copied();
    let module = sites.and_then(|s| s.module.as_ref()).and_then(entity);
    let declarations = document
        .declarations
        .iter()
        .map(|d| sites.and_then(|s| s.names.get(&d.span.0)).and_then(entity))
        .collect();
    Placed {
        file: None,
        document,
        module,
        declarations,
    }
}

/// The digests of an entity with several contents, such as files that a build chooses between: a
/// change of any of them changes these. They do not depend on the names or the order of the files.
fn combined(variants: &BTreeSet<Digests>) -> Digests {
    let join = |part: fn(&Digests) -> &Option<String>| {
        let parts: Vec<&str> = variants.iter().filter_map(|d| part(d).as_deref()).collect();
        (!parts.is_empty()).then(|| sha256_hex(parts.join("\n").as_bytes()))
    };
    Digests {
        signature: join(|d| &d.signature),
        body: join(|d| &d.body),
        body_tokens: variants.iter().filter_map(|d| d.body_tokens).max(),
    }
}

/// The outcome of a reference with these targets.
fn outcome_of(targets: Vec<Target>, kind: AmbiguityKind, unordered: bool) -> Outcome<Target> {
    match Candidates::new(targets) {
        Ok(candidates) => Outcome::Ambiguous {
            candidates,
            kind,
            unordered,
        },
        Err(one) => match one.first() {
            Some(target) => Outcome::resolved(*target),
            None => Outcome::Unresolved {
                reason: NO_PATH.to_owned(),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use scippy_model::{BaseKind, EntityKey, EntityOriginKey, FileStatus, KeyPart, Kind};

    use super::*;
    use crate::language::PackUnit;

    fn entity(file: FileIx) -> Entity {
        Entity {
            key: EntityKey {
                origin: EntityOriginKey {
                    pack: "p".into(),
                    package: None,
                },
                parents: Vec::new(),
                own: KeyPart::new("term", "x"),
            },
            kind: Kind::new(BaseKind::Variable),
            name: "x".into(),
            symbol: "s".into(),
            file,
            declaration: None,
            container: None,
            digests: None,
            family: "code".into(),
        }
    }

    /// Place a document at `path` that declares the symbol `s`, as the unit that starts at `unit`.
    fn place(facts: &mut Facts, path: &str, unit: Option<usize>) -> Result<(), ScippyError> {
        let path = ProjectRelativePath::new(path).expect("a path");
        let row = FileFacts {
            path: path.clone(),
            status: FileStatus::Indexed,
            pack: None,
            language: None,
            sha256: None,
            size: None,
            stale: false,
            references: Vec::new(),
            sites: Vec::new(),
        };
        let file = facts.add_file(row, "".into());
        let mut document = PackDocument::new(path);
        document.unit = unit.map(|first| PackUnit {
            first,
            name: None,
            apart: None,
        });
        let declared = Declared {
            entities: vec![entity(file)],
            module: None,
            declarations: vec![EntityId(0)],
            sites: Vec::new(),
            methods: Vec::new(),
        };
        facts.place(file, document, declared).map(drop)
    }

    #[test]
    fn a_symbol_of_two_units_is_one_entity_with_a_warning() {
        let mut facts = Facts::default();
        place(&mut facts, "a", Some(0)).expect("the first");
        place(&mut facts, "b", Some(1)).expect("another unit");
        assert_eq!(facts.entities.len(), 1);
        let codes: Vec<&str> = facts.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["symbol-shared"]);
        assert!(place(&mut facts, "c", None).is_err());
    }
}
