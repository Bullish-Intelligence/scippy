//! The canonical fact set projection of one analysis result.

use std::collections::{HashMap, HashSet};

use scippy_model::{
    AnalysisDocument, BaseKind, Code, Declaration, Digests, Edge, EdgeKind, Entity, EntityId,
    EntityKey, EntityOriginKey, FileFacts, FileIx, FileStatus, IdentityFamily, KeyPart, Kind, Link,
    LossReason, Outcome, OutsideEntity, OutsideId, PackageKey, ProjectRelativePath, Reference,
    ReferenceUse, Role, RunInfo, Site, Snapshot, Span, SymbolKind, Target,
};

use crate::result::AnalysisResult;

fn base_kind(kind: SymbolKind) -> BaseKind {
    match kind {
        SymbolKind::Module | SymbolKind::File => BaseKind::Module,
        SymbolKind::Class | SymbolKind::Interface | SymbolKind::Enum => BaseKind::Class,
        SymbolKind::Function => BaseKind::Function,
        SymbolKind::Method => BaseKind::Method,
        SymbolKind::Variable | SymbolKind::Constant | SymbolKind::EnumMember | SymbolKind::Key => {
            BaseKind::Variable
        }
        SymbolKind::Field | SymbolKind::Property => BaseKind::Field,
        SymbolKind::Parameter => BaseKind::Parameter,
        SymbolKind::TypeAlias | SymbolKind::Namespace | SymbolKind::TypeParameter => BaseKind::Type,
        SymbolKind::Unspecified => BaseKind::Other,
    }
}

fn kind_of(kind: SymbolKind) -> Kind {
    Kind {
        base: base_kind(kind),
        label: Some(kind.name().into()),
    }
}

fn key_of_symbol(
    text: &str,
    document_path: &str,
    pack: Option<&str>,
    display_name: &str,
    container: &[String],
    external_id: Option<&str>,
) -> EntityKey {
    let mut key = key_of_symbol_inner(text, document_path, pack, display_name, container);
    if let Some(id) = external_id {
        key.own.discriminator = Some(match key.own.discriminator.take() {
            Some(old) if old != id => format!("{old}:{id}"),
            _ => id.to_owned(),
        });
    }
    key
}

fn key_of_symbol_inner(
    text: &str,
    document_path: &str,
    pack: Option<&str>,
    display_name: &str,
    container: &[String],
) -> EntityKey {
    if text.starts_with("local ") {
        let mut parents: Vec<KeyPart> = container
            .iter()
            .map(|name| KeyPart::new("term", name.clone()))
            .collect();
        if parents.is_empty() {
            return EntityKey {
                origin: EntityOriginKey {
                    pack: pack.unwrap_or("").into(),
                    root: String::new(),
                    package: None,
                },
                parents: Vec::new(),
                own: KeyPart::new("local", text.to_owned()).with_discriminator(document_path),
            };
        }
        // Local symbols live inside their container path plus the document discriminator.
        let last = KeyPart::new("local", display_name.to_owned()).with_discriminator(document_path);
        if let Some(parent) = parents.pop() {
            parents.push(parent);
        }
        return EntityKey {
            origin: EntityOriginKey {
                pack: pack.unwrap_or("").into(),
                root: String::new(),
                package: None,
            },
            parents,
            own: last,
        };
    }
    if let Ok(parsed) = scip::symbol::parse_symbol(text) {
        let package = parsed.package.as_ref().map(|p| PackageKey {
            manager: p.manager.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
        });
        let mut parts = Vec::new();
        for d in &parsed.descriptors {
            use scip::types::descriptor::Suffix;
            let suffix = d.suffix.enum_value().unwrap_or(Suffix::Term);
            let ns = match suffix {
                Suffix::Namespace | Suffix::Package => "namespace",
                Suffix::Type => "type",
                Suffix::Method => "method",
                Suffix::Parameter => "parameter",
                Suffix::Term => "term",
                _ => "term",
            };
            let mut part = KeyPart::new(ns, d.name.clone());
            if !d.disambiguator.is_empty() {
                part.discriminator = Some(d.disambiguator.clone());
            }
            parts.push(part);
        }
        if let Some(own) = parts.pop() {
            return EntityKey {
                origin: EntityOriginKey {
                    pack: pack.unwrap_or("").into(),
                    root: String::new(),
                    package,
                },
                parents: parts,
                own,
            };
        }
    }
    let mut parents: Vec<KeyPart> = container
        .iter()
        .map(|name| KeyPart::new("term", name.clone()))
        .collect();
    parents.push(KeyPart::new("term", display_name.to_owned()));
    EntityKey {
        origin: EntityOriginKey {
            pack: pack.unwrap_or("").into(),
            root: String::new(),
            package: None,
        },
        parents: Vec::new(),
        own: KeyPart::new("term", display_name.to_owned()).with_discriminator(document_path),
    }
}

/// The ids of the entities and the outside entities, by symbol string.
#[derive(Default)]
struct Targets<'a> {
    global: HashMap<&'a str, EntityId>,
    /// The symbols that only one file can name, with that file.
    local: HashMap<(FileIx, &'a str), EntityId>,
    outside: HashMap<&'a str, OutsideId>,
    /// The outside entities, in the order of their ids.
    list: Vec<OutsideEntity>,
}

impl<'a> Targets<'a> {
    fn declare(&mut self, file: FileIx, symbol: &'a str, id: EntityId) {
        if symbol.starts_with("local ") {
            self.local.insert((file, symbol), id);
        } else {
            self.global.insert(symbol, id);
        }
    }

    fn entity(&self, file: FileIx, symbol: &str) -> Option<EntityId> {
        self.local
            .get(&(file, symbol))
            .or_else(|| self.global.get(symbol))
            .copied()
    }

    /// The target that `symbol` names in `file`. A symbol that no record declares becomes an
    /// outside entity without a kind and a name, so every fact keeps its target.
    fn of(&mut self, file: FileIx, symbol: &'a str) -> Target {
        if let Some(id) = self.entity(file, symbol) {
            return Target::Entity(id);
        }
        Target::Outside(self.outside(symbol, Kind::new(BaseKind::Other), ""))
    }

    fn outside(&mut self, symbol: &'a str, kind: Kind, name: &str) -> OutsideId {
        *self.outside.entry(symbol).or_insert_with(|| {
            self.list.push(OutsideEntity {
                key: symbol.to_owned(),
                kind,
                name: name.to_owned(),
            });
            OutsideId(self.list.len() as u32 - 1)
        })
    }
}

/// The place of a fact: its file and its span.
type Place = (FileIx, (u32, u32));

fn span((start, end): (u32, u32)) -> Span {
    Span::new(start, end)
}

/// The declared entities of one document, without their containers.
fn entities_of(document: &AnalysisDocument, file: FileIx) -> impl Iterator<Item = Entity> + '_ {
    let family: Code = match document.identity {
        IdentityFamily::Notes => "notes".into(),
        IdentityFamily::Code => "code".into(),
    };
    document.symbols.iter().map(move |symbol| {
        let decl = symbol.decl.as_ref();
        let external_id = decl
            .and_then(|d| d.outline.as_ref())
            .and_then(|o| o.external_id.as_deref());
        Entity {
            key: key_of_symbol(
                symbol.symbol.as_str(),
                document.path.as_str(),
                document.pack.as_deref(),
                &symbol.display_name,
                decl.map_or(&[], |d| &d.container),
                external_id,
            ),
            kind: kind_of(symbol.kind),
            name: symbol.display_name.clone(),
            symbol: symbol.symbol.as_str().to_owned(),
            file,
            declaration: decl.map(|d| Declaration {
                container: d.container.clone(),
                parent: d.parent.clone(),
                outline: d.outline.clone(),
            }),
            container: None,
            digests: decl
                .filter(|d| {
                    d.sig_digest.is_some() || d.body_digest.is_some() || d.body_tokens.is_some()
                })
                .map(|d| Digests {
                    signature: d.sig_digest.clone(),
                    body: d.body_digest.clone(),
                    body_tokens: d.body_tokens,
                }),
            family: family.clone(),
        }
    })
}

impl AnalysisResult {
    /// The canonical fact set. Files, entity keys, typed reference outcomes, and edges are
    /// derived once here. The store reads this value and nothing else.
    pub fn snapshot(&self) -> Snapshot {
        let (mut files, file_at) = self.fact_files();
        let mut entities: Vec<Entity> = Vec::new();
        let mut targets = Targets::default();
        for document in self.documents() {
            let file = file_at[document.path.as_str()];
            for (symbol, entity) in document.symbols.iter().zip(entities_of(document, file)) {
                targets.declare(
                    file,
                    symbol.symbol.as_str(),
                    EntityId(entities.len() as u32),
                );
                entities.push(entity);
            }
        }
        for entity in &mut entities {
            entity.container = entity
                .declaration
                .as_ref()
                .and_then(|d| targets.global.get(d.parent.as_deref()?).copied());
        }
        for external in self.external_symbols() {
            targets.outside(
                external.symbol.as_str(),
                kind_of(external.kind),
                &external.display_name,
            );
        }
        for document in self.documents() {
            let file = file_at[document.path.as_str()];
            // A site of a symbol that the document does not declare is lost with its symbol, so
            // the containers count the sites that stay.
            let mut kept: Vec<Option<u32>> = Vec::with_capacity(document.sites.len());
            let sites = &mut files[file.0 as usize].sites;
            for site in &document.sites {
                let entity = targets.entity(file, site.symbol.as_str());
                kept.push(entity.map(|_| sites.len() as u32));
                let Some(entity) = entity else { continue };
                sites.push(Site {
                    entity,
                    kind: site.kind,
                    name: span(site.anchor),
                    extent: span(site.extent),
                    body: site.body.map(span),
                    container: site.container,
                });
            }
            for site in sites {
                site.container = site
                    .container
                    .and_then(|c| kept.get(c as usize).copied().flatten());
            }
        }
        let mut edges = self.reference_facts(&mut files, &file_at, &mut targets);
        edges.extend(self.declared_edges(&file_at, &mut targets));
        let mut snapshot = Snapshot {
            run: RunInfo {
                tool_version: self.tool_version().to_owned(),
                project_root: self.project_root().into_owned(),
                options: self.options().to_owned(),
                root_mode: self.root_mode(),
                shards: self.shards().to_vec(),
                inputs: self.support_inputs().to_vec(),
            },
            files,
            entities,
            outside: targets.list,
            edges,
            losses: self.lost_input().to_vec(),
            diagnostics: self.diagnostics().to_vec(),
        };
        snapshot.canonicalize();
        snapshot
    }

    /// One row for each accepted file. A lost file can have a document too, as a note that the
    /// run could not read has: the file is lost, and it keeps the facts of the document.
    fn fact_files(&self) -> (Vec<FileFacts>, HashMap<&str, FileIx>) {
        let mut files: Vec<FileFacts> = Vec::new();
        let mut at: HashMap<&str, FileIx> = HashMap::new();
        for lost in self.lost_files() {
            let Ok(path) = ProjectRelativePath::new(&lost.path) else {
                continue;
            };
            let reason =
                LossReason::from_code(&lost.reason).unwrap_or(LossReason::UnclassifiedError);
            at.entry(lost.path.as_str()).or_insert_with(|| {
                files.push(FileFacts {
                    path,
                    status: FileStatus::Lost(reason),
                    pack: lost.pack.clone(),
                    language: None,
                    real_path: lost.real_path.clone(),
                    sha256: lost.sha256.clone(),
                    size: None,
                    stale: false,
                    references: Vec::new(),
                    sites: Vec::new(),
                });
                FileIx(files.len() as u32 - 1)
            });
        }
        for document in self.documents() {
            let language = (!document.language.is_empty()).then(|| document.language.clone());
            if let Some(ix) = at.get(document.path.as_str()) {
                let file = &mut files[ix.0 as usize];
                file.language = language;
                file.pack = file.pack.take().or_else(|| document.pack.clone());
                continue;
            }
            at.insert(document.path.as_str(), FileIx(files.len() as u32));
            files.push(FileFacts {
                path: document.path.clone(),
                status: FileStatus::Indexed,
                pack: document.pack.clone(),
                language,
                real_path: document.real_path.clone(),
                sha256: document.sha256.clone(),
                // A stub has no text of its own, so it has no hash and no size.
                size: document
                    .sha256
                    .is_some()
                    .then_some(document.source.len() as u64),
                stale: document.stale,
                references: Vec::new(),
                sites: Vec::new(),
            });
        }
        (files, at)
    }

    /// Fill the references of the files. Return the edges that stand at a reference: imports,
    /// inheritance, links, and embeds.
    fn reference_facts<'a>(
        &'a self,
        files: &mut [FileFacts],
        file_at: &HashMap<&'a str, FileIx>,
        targets: &mut Targets<'a>,
    ) -> Vec<Edge> {
        // The import and definition occurrences say how a reference uses its target.
        let mut imports: HashSet<(Place, &str)> = HashSet::new();
        let mut definitions: HashSet<(Place, &str)> = HashSet::new();
        for document in self.documents() {
            let file = file_at[document.path.as_str()];
            for o in &document.occurrences {
                let at = ((file, (o.start, o.end)), o.symbol.as_str());
                match o.role {
                    Role::Import => imports.insert(at),
                    Role::Definition => definitions.insert(at),
                    Role::Reference | Role::ReadAccess => false,
                };
            }
        }
        let mut linked: HashMap<Place, ReferenceUse> = HashMap::new();
        for edge in self.edges() {
            let (Some(&file), Some(usage)) = (
                file_at.get(edge.path.as_str()),
                match edge.kind.as_str() {
                    "link" => Some(ReferenceUse::Link),
                    "embed" => Some(ReferenceUse::Embed),
                    _ => None,
                },
            ) else {
                continue;
            };
            for place in [edge.reference_span, edge.anchor_span]
                .into_iter()
                .flatten()
            {
                // A place that is a link and an embed is a link.
                let known = linked.entry((file, place)).or_insert(usage);
                *known = (*known).max(usage);
            }
        }

        let mut edges = Vec::new();
        let mut outcomes: HashMap<Place, Outcome<Target>> = HashMap::new();
        for reference in self.references() {
            let Some(&file) = file_at.get(reference.path.as_str()) else {
                debug_assert!(false, "a reference lies in no document: {}", reference.path);
                continue;
            };
            let place = (file, (reference.start, reference.end));
            let outcome = reference.outcome.map(|symbol| targets.of(file, symbol));
            let symbol = reference.outcome.target().map(String::as_str);
            let is =
                |set: &HashSet<(Place, &str)>| symbol.is_some_and(|s| set.contains(&(place, s)));
            if is(&imports) {
                edges.push(Edge {
                    kind: EdgeKind::Import,
                    file,
                    span: Some(span(place.1)),
                    from: None,
                    to: outcome.clone(),
                    link: None,
                });
            }
            let usage = match linked.get(&place) {
                _ if is(&definitions) => ReferenceUse::Definition,
                Some(usage) => *usage,
                None if is(&imports) => ReferenceUse::Import,
                None => ReferenceUse::Use,
            };
            outcomes.insert(place, outcome.clone());
            files[file.0 as usize].references.push(Reference {
                span: span(place.1),
                usage,
                kind: reference.kind,
                outcome,
            });
        }
        for edge in self.edges() {
            let (Some(&file), Some(kind)) = (
                file_at.get(edge.path.as_str()),
                EdgeKind::from_code(&edge.kind),
            ) else {
                continue;
            };
            let at = |place: Option<(u32, u32)>| outcomes.get(&(file, place?));
            let link = Link {
                kind: edge.link_kind.clone(),
                label: edge.label.clone(),
                state: edge.state.clone(),
                anchor_state: edge.anchor_state.clone(),
                anchor: at(edge.anchor_span).and_then(|o| o.target().copied()),
            };
            edges.push(Edge {
                kind,
                file,
                span: Some(span(edge.span)),
                from: edge.source.as_deref().map(|s| targets.of(file, s)),
                to: at(edge.reference_span)
                    .cloned()
                    .unwrap_or_else(|| Outcome::Unresolved {
                        reason: "missing-target".to_owned(),
                    }),
                link: (link != Link::default()).then_some(link),
            });
        }
        edges
    }

    /// The edges that the declarations carry: overrides and aliases.
    fn declared_edges<'a>(
        &'a self,
        file_at: &HashMap<&'a str, FileIx>,
        targets: &mut Targets<'a>,
    ) -> Vec<Edge> {
        let mut edges = Vec::new();
        for document in self.documents() {
            let file = file_at[document.path.as_str()];
            let mut seen: HashSet<(EdgeKind, Target, Target)> = HashSet::new();
            for symbol in &document.symbols {
                let from = targets.of(file, symbol.symbol.as_str());
                for (kind, named) in [
                    (EdgeKind::Override, &symbol.implements),
                    (EdgeKind::Alias, &symbol.references),
                ] {
                    for target in named {
                        let to = targets.of(file, target.as_str());
                        if seen.insert((kind, from, to)) {
                            edges.push(Edge {
                                kind,
                                file,
                                span: None,
                                from: Some(from),
                                to: Outcome::resolved(to),
                                link: None,
                            });
                        }
                    }
                }
            }
        }
        edges
    }
}
