//! The canonical fact set projection of one analysis result.

use std::collections::{BTreeMap, HashMap, HashSet};

use scippy_model::{
    AmbiguityKind, BaseKind, Code, Declaration, Digests, Entity, EntityId, EntityKey,
    EntityOriginKey, FactSpan, FileFacts, FileIx, FileStatus, KeyPart, Kind, Outcome,
    OutsideEntity, OutsideId, PackageKey, Relation, RelationEnd, RelationKind, Role, RunInfo, Site,
    Snapshot, SymbolKind, Target, Unit,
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

impl AnalysisResult {
    /// The canonical fact set. Files, entity keys, typed reference outcomes, and relations are
    /// derived once here; the store and the SCIP edge project this value.
    pub fn snapshot(&self) -> Snapshot {
        let mut snapshot = Snapshot {
            run: RunInfo {
                tool_version: self.tool_version().to_owned(),
                project_root: self.project_root().into_owned(),
                options: self.options().to_owned(),
            },
            units: vec![Unit {
                root: String::new(),
                digest: self
                    .documents()
                    .iter()
                    .map(|d| d.sha256.clone().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(""),
            }],
            files: Vec::new(),
            entities: Vec::new(),
            outside: Vec::new(),
            relations: Vec::new(),
            losses: self.lost_input().to_vec(),
            diagnostics: self.diagnostics().to_vec(),
        };
        let mut entity_by_symbol: BTreeMap<String, EntityId> = BTreeMap::new();
        let mut local_entity: BTreeMap<(String, String), EntityId> = BTreeMap::new();
        let mut outside_by_symbol: BTreeMap<String, OutsideId> = BTreeMap::new();

        // Entities and sites of the documents first.
        let repaired_files: HashSet<&str> = self
            .diagnostics()
            .iter()
            .filter(|d| d.code == "repaired-syntax")
            .filter_map(|d| d.file.as_deref())
            .collect();
        let mut file_index: BTreeMap<String, FileIx> = BTreeMap::new();
        for document in self.documents() {
            let ix = FileIx(snapshot.files.len() as u32);
            file_index.insert(document.path.as_str().to_owned(), ix);
            let repaired = repaired_files.contains(document.path.as_str());
            snapshot.files.push(FileFacts {
                path: document.path.clone(),
                pack: document.pack.clone(),
                status: FileStatus::Indexed {
                    repaired,
                    partial: false,
                },
                sha256: document.sha256.clone(),
                source: Some(document.source.clone()),
                stale: document.stale,
                references: Vec::new(),
                sites: Vec::new(),
            });
            let family: Code = if document.identity == scippy_model::IdentityFamily::Notes {
                "notes".into()
            } else {
                "code".into()
            };
            for symbol in &document.symbols {
                let container_names: Vec<String> = symbol
                    .decl
                    .as_ref()
                    .map(|d| d.container.clone())
                    .unwrap_or_default();
                let external_id = symbol
                    .decl
                    .as_ref()
                    .and_then(|d| d.outline.as_ref())
                    .and_then(|o| o.external_id.as_deref());
                let key = key_of_symbol(
                    symbol.symbol.as_str(),
                    document.path.as_str(),
                    document.pack.as_deref(),
                    &symbol.display_name,
                    &container_names,
                    external_id,
                );
                let id = EntityId(snapshot.entities.len() as u32);
                let digests = symbol.decl.as_ref().and_then(|d| {
                    (d.sig_digest.is_some() || d.body_digest.is_some() || d.body_tokens.is_some())
                        .then(|| Digests {
                            signature: d.sig_digest.clone(),
                            body: d.body_digest.clone(),
                            body_tokens: d.body_tokens,
                        })
                });
                snapshot.entities.push(Entity {
                    key,
                    kind: kind_of(symbol.kind),
                    name: symbol.display_name.clone(),
                    symbol: (!symbol.symbol.is_local()).then(|| symbol.symbol.as_str().to_owned()),
                    declaration: symbol.decl.as_ref().map(|d| Declaration {
                        file: ix,
                        container: d.container.clone(),
                        parent: d.parent.clone(),
                        outline: d.outline.clone(),
                    }),
                    container: None,
                    digests,
                    family: family.clone(),
                });
                if symbol.symbol.is_local() {
                    local_entity.insert(
                        (
                            document.path.as_str().to_owned(),
                            symbol.symbol.as_str().to_owned(),
                        ),
                        id,
                    );
                } else {
                    entity_by_symbol.insert(symbol.symbol.as_str().to_owned(), id);
                }
            }
            for site in &document.sites {
                let Some(&entity) = entity_by_symbol.get(site.symbol.as_str()) else {
                    continue;
                };
                let file = &mut snapshot.files[ix.0 as usize];
                file.sites.push(Site {
                    entity,
                    name: FactSpan::new(site.anchor.0, site.anchor.1),
                    extent: FactSpan::new(site.extent.0, site.extent.1),
                    body: site.body.map(|b| FactSpan::new(b.0, b.1)),
                });
            }
        }
        // Container links from the declaration records, after all entities exist.
        for document in self.documents() {
            for symbol in &document.symbols {
                let entity_id = if symbol.symbol.is_local() {
                    local_entity
                        .get(&(
                            document.path.as_str().to_owned(),
                            symbol.symbol.as_str().to_owned(),
                        ))
                        .copied()
                } else {
                    entity_by_symbol.get(symbol.symbol.as_str()).copied()
                };
                let Some(entity_id) = entity_id else { continue };
                let container = symbol.decl.as_ref().and_then(|d| {
                    d.parent
                        .as_ref()
                        .and_then(|p| entity_by_symbol.get(p).copied())
                });
                snapshot.entities[entity_id.0 as usize].container = container;
            }
        }
        // Lost files are part of the accepted file list.
        for lost in self.lost_files() {
            if file_index.contains_key(&lost.path) {
                continue;
            }
            let reason = scippy_model::LossReason::from_code(&lost.reason)
                .unwrap_or(scippy_model::LossReason::UnclassifiedError);
            let path = match scippy_model::ProjectRelativePath::new(&lost.path) {
                Ok(path) => path,
                Err(_) => continue,
            };
            file_index.insert(lost.path.clone(), FileIx(snapshot.files.len() as u32));
            snapshot.files.push(FileFacts {
                path,
                pack: lost.pack.clone(),
                status: FileStatus::Lost(reason),
                sha256: lost.sha256.clone(),
                source: None,
                stale: false,
                references: Vec::new(),
                sites: Vec::new(),
            });
        }

        // Outside entities: the external symbols first, then any target that names none.
        for external in self.external_symbols() {
            let id = OutsideId(snapshot.outside.len() as u32);
            snapshot.outside.push(OutsideEntity {
                key: external.symbol.as_str().to_owned(),
                kind: kind_of(external.kind),
                name: external.display_name.clone(),
            });
            outside_by_symbol.insert(external.symbol.as_str().to_owned(), id);
        }
        let outside_for = |snapshot: &mut Snapshot,
                           outside_by_symbol: &mut BTreeMap<String, OutsideId>,
                           symbol: &str|
         -> OutsideId {
            if let Some(id) = outside_by_symbol.get(symbol) {
                return *id;
            }
            let id = OutsideId(snapshot.outside.len() as u32);
            snapshot.outside.push(OutsideEntity {
                key: symbol.to_owned(),
                kind: Kind::new(BaseKind::Other),
                name: symbol.to_owned(),
            });
            outside_by_symbol.insert(symbol.to_owned(), id);
            id
        };

        // Occurrence roles by (path, start, end).
        let mut occurrence_role: BTreeMap<(String, u32, u32), Role> = BTreeMap::new();
        for document in self.documents() {
            for o in &document.occurrences {
                occurrence_role.insert((document.path.as_str().to_owned(), o.start, o.end), o.role);
            }
        }
        let target_for = |snapshot: &mut Snapshot,
                          entity_by_symbol: &BTreeMap<String, EntityId>,
                          outside_by_symbol: &mut BTreeMap<String, OutsideId>,
                          symbol: &str|
         -> Target {
            if let Some(id) = entity_by_symbol.get(symbol) {
                return Target::Entity(*id);
            }
            Target::Outside(outside_for(snapshot, outside_by_symbol, symbol))
        };
        for reference in self.references() {
            let Some(&ix) = file_index.get(&reference.path) else {
                continue;
            };
            let role = occurrence_role
                .get(&(reference.path.clone(), reference.start, reference.end))
                .copied()
                .unwrap_or(Role::Reference);
            let outcome = match &reference.outcome {
                scippy_model::ReferenceOutcome::Resolved { target, .. } => {
                    let target = if let Some(id) =
                        local_entity.get(&(reference.path.clone(), target.clone()))
                    {
                        Target::Entity(*id)
                    } else {
                        // A local symbol has a document-scoped key.
                        target_for(
                            &mut snapshot,
                            &entity_by_symbol,
                            &mut outside_by_symbol,
                            target,
                        )
                    };
                    Outcome::Resolved(target)
                }
                scippy_model::ReferenceOutcome::Ambiguous {
                    candidates, kind, ..
                } => {
                    let mut targets: Vec<Target> = candidates
                        .iter()
                        .map(|c| {
                            if let Some(id) = local_entity.get(&(reference.path.clone(), c.clone()))
                            {
                                Target::Entity(*id)
                            } else {
                                target_for(
                                    &mut snapshot,
                                    &entity_by_symbol,
                                    &mut outside_by_symbol,
                                    c,
                                )
                            }
                        })
                        .collect();
                    targets.sort_by_key(|t| match t {
                        Target::Entity(id) => (0u8, id.0),
                        Target::Outside(id) => (1u8, id.0),
                    });
                    let ambiguity = match kind {
                        AmbiguityKind::Union => AmbiguityKind::Union,
                        AmbiguityKind::Competing => AmbiguityKind::Competing,
                    };
                    match scippy_model::Candidates::new(targets) {
                        Ok(candidates) => Outcome::Ambiguous {
                            candidates,
                            kind: ambiguity,
                        },
                        Err(_) => Outcome::unresolved("ambiguous"),
                    }
                }
                scippy_model::ReferenceOutcome::Unresolved { reason } => Outcome::Unresolved {
                    reason: reason.clone().into(),
                    exact: true,
                },
                scippy_model::ReferenceOutcome::Bounded { bound } => Outcome::Unresolved {
                    reason: bound.code().into(),
                    exact: false,
                },
            };
            snapshot.files[ix.0 as usize]
                .references
                .push(scippy_model::Reference {
                    span: FactSpan::new(reference.start, reference.end),
                    role,
                    outcome,
                    route: None,
                });
        }

        // Overrides from the implements vectors.
        for document in self.documents() {
            for symbol in &document.symbols {
                let Some(&from_id) = entity_by_symbol.get(symbol.symbol.as_str()) else {
                    continue;
                };
                for base in &symbol.implements {
                    let to = entity_by_symbol
                        .get(base.as_str())
                        .map(|id| Outcome::Resolved(Target::Entity(*id)))
                        .unwrap_or_else(|| {
                            Outcome::Resolved(Target::Outside(outside_for(
                                &mut snapshot,
                                &mut outside_by_symbol,
                                base.as_str(),
                            )))
                        });
                    snapshot.relations.push(Relation {
                        kind: RelationKind::Overrides,
                        from: RelationEnd::Entity(from_id),
                        to,
                        at: None,
                        state: None,
                    });
                }
            }
        }
        // Edges from inheritance, links, and embeds. An edge takes the outcome of the first
        // reference at its span.
        let mut at_span: HashMap<(FileIx, u32, u32), Outcome> = HashMap::new();
        for (ix, file) in snapshot.files.iter().enumerate() {
            for reference in &file.references {
                at_span
                    .entry((FileIx(ix as u32), reference.span.start, reference.span.end))
                    .or_insert_with(|| reference.outcome.clone());
            }
        }
        for edge in self.edges() {
            let kind = match edge.kind.as_str() {
                "inheritance" => RelationKind::Inherits,
                "override" => RelationKind::Overrides,
                "link" => RelationKind::Link,
                "embed" => RelationKind::Embed,
                other => RelationKind::Other(other.into()),
            };
            let from = edge
                .source
                .as_deref()
                .and_then(|s| entity_by_symbol.get(s).copied())
                .map_or_else(
                    || {
                        file_index
                            .get(&edge.path)
                            .copied()
                            .map(RelationEnd::File)
                            .unwrap_or(RelationEnd::File(FileIx(0)))
                    },
                    RelationEnd::Entity,
                );
            let to = {
                let target_span = edge.reference_span.unwrap_or(edge.span);
                file_index
                    .get(&edge.path)
                    .and_then(|&ix| at_span.get(&(ix, target_span.0, target_span.1)))
                    .cloned()
                    .unwrap_or_else(|| Outcome::unresolved("missing-target"))
            };
            snapshot.relations.push(Relation {
                kind,
                from,
                to,
                at: file_index
                    .get(&edge.path)
                    .map(|ix| (*ix, FactSpan::new(edge.span.0, edge.span.1))),
                state: edge.state.clone().map(Into::into),
            });
        }
        snapshot.canonicalize();
        snapshot
    }
}
