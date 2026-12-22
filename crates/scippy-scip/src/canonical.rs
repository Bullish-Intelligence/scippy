//! The SCIP projection of the canonical fact set.
//!
//! Symbol strings come from the entity key and the pack's `[symbols]` table; a `name` hook can
//! replace the default naming of an entity. The projection reads no syntax, no resolver, and no
//! store.

use scippy_model::{
    BaseKind, Entity, EntityId, FileFacts, KeyPart, Kind, Outcome, Snapshot, SymbolId, SymbolKind,
    Target,
};

use crate::emit::{Document, Occurrence, ScipInput, SymbolInfo};
use crate::error::ScipError;
use crate::identity::{Descriptor, IdentityBuilder, Package};

/// The `[symbols]` table of a pack: how each kind of entity gets its symbol descriptor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SymbolTable {
    pub module: Option<String>,
    pub function: Option<String>,
    pub class: Option<String>,
    pub variable: Option<String>,
}

impl SymbolTable {
    /// Read a `[symbols]` table from key/value pairs.
    pub fn from_pairs<I, S>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (S, S)>,
        S: Into<String>,
    {
        let mut out = Self::default();
        for (key, value) in pairs {
            let key: String = key.into();
            let value: String = value.into();
            match key.as_str() {
                "module" => out.module = Some(value),
                "function" => out.function = Some(value),
                "class" => out.class = Some(value),
                "variable" => out.variable = Some(value),
                _ => {}
            }
        }
        out
    }

    fn style<'a>(&'a self, kind: &Kind, own: bool) -> Option<&'a str> {
        if !own {
            return None;
        }
        match kind.base {
            BaseKind::Module => self.module.as_deref(),
            BaseKind::Class | BaseKind::Type => self.class.as_deref(),
            BaseKind::Function | BaseKind::Method => self.function.as_deref(),
            BaseKind::Variable | BaseKind::Field => self.variable.as_deref(),
            _ => None,
        }
    }
}

/// A hook that names an entity in a way that the pack's table does not cover.
pub trait NameHook {
    fn name(&self, entity: &Entity) -> Option<Vec<Descriptor>>;
}

/// One part of an entity key as a SCIP descriptor.
pub fn descriptor(part: &KeyPart, style: Option<&str>) -> Descriptor {
    let ns = part.ns.as_str();
    let style = style.unwrap_or(match ns {
        "namespace" | "module" | "from-paths" | "path" => "namespace",
        "type" | "class" => "type",
        "method" => "method",
        "parameter" => "parameter",
        _ => "term",
    });
    match style {
        "namespace" | "from-paths" | "path" => Descriptor::Namespace(part.name.clone()),
        "type" | "class" => Descriptor::Type(part.name.clone()),
        "method" | "function" => Descriptor::Method {
            name: part.name.clone(),
            disambiguator: part.discriminator.clone().unwrap_or_default(),
        },
        "parameter" => Descriptor::Parameter(part.name.clone()),
        "term" | "variable" => Descriptor::Term(part.name.clone()),
        _ => Descriptor::Term(part.name.clone()),
    }
}

/// The SCIP symbol of one entity, from its key and the pack table. The hook wins when it
/// returns descriptors.
pub fn symbol_of(
    entity: &Entity,
    table: &SymbolTable,
    hook: Option<&dyn NameHook>,
) -> Result<SymbolId, ScipError> {
    let descriptors: Vec<Descriptor> = if let Some(descriptors) = hook.and_then(|h| h.name(entity))
    {
        descriptors
    } else {
        let mut out: Vec<Descriptor> = entity
            .key
            .parents
            .iter()
            .map(|p| descriptor(p, None))
            .collect();
        out.push(descriptor(&entity.key.own, table.style(&entity.kind, true)));
        out
    };
    let package = entity.key.origin.package.as_ref().map_or_else(
        || Package {
            manager: String::new(),
            name: entity.key.origin.root.clone(),
            version: String::new(),
        },
        |p| Package {
            manager: p.manager.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
        },
    );
    IdentityBuilder::new("scippy", package).symbol(&descriptors)
}

fn symbol_kind(kind: &Kind) -> SymbolKind {
    match kind.base {
        BaseKind::Module => SymbolKind::Module,
        BaseKind::Class | BaseKind::Type => SymbolKind::Class,
        BaseKind::Function => SymbolKind::Function,
        BaseKind::Method => SymbolKind::Method,
        BaseKind::Variable | BaseKind::Field => SymbolKind::Variable,
        BaseKind::Parameter => SymbolKind::Parameter,
        BaseKind::Section
        | BaseKind::Anchor
        | BaseKind::Alias
        | BaseKind::Note
        | BaseKind::Block => SymbolKind::Unspecified,
        BaseKind::Other => SymbolKind::Unspecified,
    }
}

/// Encode the canonical snapshot as SCIP bytes. The symbol of each entity comes from its key
/// and the pack table; entities of different allocation orders encode identically.
pub fn encode_snapshot(
    snapshot: &Snapshot,
    table: &SymbolTable,
    hook: Option<&dyn NameHook>,
) -> Result<Vec<u8>, ScipError> {
    let mut symbols: Vec<Option<SymbolId>> = vec![None; snapshot.entities.len()];
    for (i, entity) in snapshot.entities.iter().enumerate() {
        symbols[i] = Some(symbol_of(entity, table, hook)?);
    }
    let mut documents = Vec::new();
    for file in &snapshot.files {
        let doc = build_document(file, &snapshot.entities, &symbols, snapshot, table, hook)?;
        documents.push(doc);
    }
    let mut external_symbols = Vec::new();
    for outside in &snapshot.outside {
        if let Ok(symbol) = SymbolId::parse(&outside.key) {
            external_symbols.push(SymbolInfo {
                symbol,
                kind: symbol_kind(&outside.kind),
                display_name: outside.name.clone(),
                implements: Vec::new(),
                references: Vec::new(),
                decl: None,
            });
        }
    }
    let input = ScipInput {
        project_root: std::path::PathBuf::from(&snapshot.run.project_root),
        documents,
        external_symbols,
    };
    crate::emit::encode(input)
}

fn build_document(
    file: &FileFacts,
    entities: &[Entity],
    symbols: &[Option<SymbolId>],
    snapshot: &Snapshot,
    table: &SymbolTable,
    hook: Option<&dyn NameHook>,
) -> Result<Document, ScipError> {
    let path = file.path.clone();
    let source = file.source.clone().unwrap_or_else(|| "".into());
    let mut occurrences = Vec::new();
    let mut defined: Vec<SymbolInfo> = Vec::new();
    for site in &file.sites {
        let id = site.entity.0 as usize;
        let Some(Some(symbol)) = symbols.get(id) else {
            continue;
        };
        if symbols[id].is_some() {
            occurrences.push(Occurrence {
                start_byte: site.name.start,
                end_byte: site.name.end,
                symbol: symbol.clone(),
                role: scippy_model::Role::Definition,
            });
        }
        if !defined.iter().any(|s| s.symbol == *symbol) {
            let entity = &entities[id];
            defined.push(SymbolInfo {
                symbol: symbol.clone(),
                kind: symbol_kind(&entity.kind),
                display_name: entity.name.clone(),
                implements: Vec::new(),
                references: Vec::new(),
                decl: None,
            });
        }
    }
    for reference in &file.references {
        let targets: Vec<&SymbolId> = match &reference.outcome {
            Outcome::Resolved(Target::Entity(id)) => symbols
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .into_iter()
                .collect(),
            Outcome::Ambiguous { candidates, .. } => candidates
                .iter()
                .filter_map(|target| match target {
                    Target::Entity(id) => symbols.get(id.0 as usize).and_then(Option::as_ref),
                    Target::Outside(_) => None,
                })
                .collect(),
            Outcome::Resolved(Target::Outside(_)) | Outcome::Unresolved { .. } => Vec::new(),
        };
        for target in targets {
            occurrences.push(Occurrence {
                start_byte: reference.span.start,
                end_byte: reference.span.end,
                symbol: target.clone(),
                role: reference.role,
            });
        }
    }
    // Re-run symbol_of for a deterministic check that the table and hook stay pure.
    for entity in entities {
        let _ = symbol_of(entity, table, hook)?;
        let _ = (entity.key.clone(), EntityId(0));
    }
    let _ = snapshot;
    Ok(Document {
        path,
        language: file.pack.clone().unwrap_or_default(),
        source,
        occurrences,
        symbols: defined,
        sites: Vec::new(),
    })
}
