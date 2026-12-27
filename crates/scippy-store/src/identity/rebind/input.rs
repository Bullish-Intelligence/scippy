//! The items of one family: what a pass reads from the snapshot.

use super::*;
use crate::identity::join_container;
use scippy_model::{Entity, EntityId, OutlineKind, OutlineRecord};
use sha2::{Digest as _, Sha256};

/// One declaration of the new run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    /// The identity key. A child has no key of its own: the engine builds it from the entity id
    /// of the parent and `child_name`. The field of a child is ignored.
    pub key: String,
    pub kind: EntityKind,
    pub symbol: Option<String>,
    pub path: String,
    /// The other files that declare it, when the files of a unit share one declaration.
    pub also_in: Vec<String>,
    pub name: String,
    /// The display names of the containers, joined by `CONTAINER_SEPARATOR`.
    pub container: String,
    pub sig_digest: Option<String>,
    pub body_digest: Option<String>,
    pub body_tokens: Option<i64>,
    /// The key of the parent item, for a child (a parameter).
    pub parent_key: Option<String>,
    /// The name of a child below its parent.
    pub child_name: Option<String>,
}

impl Item {
    pub fn is_child(&self) -> bool {
        self.parent_key.is_some()
    }

    pub fn variable(&self) -> bool {
        self.kind == EntityKind::Variable
    }
}

/// What one rebinding of one family reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Input {
    pub input_digest: String,
    pub family: Family,
    pub items: Vec<Item>,
    /// The path of each file of the new run, with its `sha256` when it has one.
    pub files: BTreeMap<String, Option<String>>,
    /// The paths and hashes of the previous run.
    pub old_files: Option<BTreeMap<String, String>>,
}

/// An entity with a declaration and a symbol, at the path of its file.
struct Declared<'a> {
    path: &'a str,
    sha256: Option<&'a str>,
    symbol: &'a str,
    id: EntityId,
    entity: &'a Entity,
}

/// The declared entities of one identity family, by path and then by symbol. The order is the
/// one of the documents and their symbols, so the first of two equal keys is always the same.
fn declared(snapshot: &Snapshot, notes: bool) -> Vec<Declared<'_>> {
    let mut out: Vec<Declared<'_>> = snapshot
        .entities
        .iter()
        .zip((0..).map(EntityId))
        .filter(|(entity, _)| (entity.family.as_str() == "notes") == notes)
        .filter_map(|(entity, id)| {
            entity.declaration.as_ref()?;
            let file = snapshot.files.get(entity.file.0 as usize)?;
            Some(Declared {
                path: file.path.as_str(),
                sha256: file.sha256.as_deref(),
                symbol: &entity.symbol,
                id,
                entity,
            })
        })
        .collect();
    out.sort_by(|a, b| (a.path, a.symbol).cmp(&(b.path, b.symbol)));
    out
}

fn all_files(snapshot: &Snapshot) -> BTreeMap<String, Option<String>> {
    snapshot
        .files
        .iter()
        .map(|f| (f.path.as_str().to_owned(), f.sha256.clone()))
        .collect()
}

/// The files that hold a site of each entity.
fn sites(snapshot: &Snapshot) -> HashMap<EntityId, BTreeSet<&str>> {
    let mut out: HashMap<EntityId, BTreeSet<&str>> = HashMap::new();
    for file in &snapshot.files {
        for site in &file.sites {
            out.entry(site.entity)
                .or_default()
                .insert(file.path.as_str());
        }
    }
    out
}

impl Input {
    /// The input of the code family.
    pub fn code(snapshot: &Snapshot, options: &BindOptions) -> Self {
        let mut items = Vec::new();
        let mut seen: HashSet<(Option<String>, String)> = HashSet::new();
        let sites = sites(snapshot);
        for Declared {
            id,
            path,
            symbol,
            entity,
            ..
        } in declared(snapshot, false)
        {
            let Some(decl) = &entity.declaration else {
                continue;
            };
            let Some(key) = symbol_key(symbol) else {
                continue;
            };
            let kind = entity_kind(entity.kind.label.as_ref().map_or("", |l| l.as_str()));
            let (key, parent_key, child_name) = if kind == EntityKind::Parameter {
                let Some(parent) = decl.parent.as_deref().and_then(symbol_key) else {
                    continue;
                };
                (String::new(), Some(parent), Some(entity.name.clone()))
            } else {
                (key, None, None)
            };
            let dedupe = match &parent_key {
                Some(parent) => (Some(parent.clone()), entity.name.clone()),
                None => (None, key.clone()),
            };
            if !seen.insert(dedupe) {
                continue;
            }
            let digests = entity.digests.as_ref();
            items.push(Item {
                key,
                kind,
                symbol: Some(symbol.to_owned()),
                path: path.to_owned(),
                also_in: sites
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .filter(|other| **other != path)
                    .map(|other| (*other).to_owned())
                    .collect(),
                name: entity.name.clone(),
                container: join_container(&decl.container),
                sig_digest: digests.and_then(|d| d.signature.clone()),
                body_digest: digests.and_then(|d| d.body.clone()),
                body_tokens: digests.and_then(|d| d.body_tokens).map(i64::from),
                parent_key,
                child_name,
            });
        }
        // A fixed order gives fixed ids when the id source counts.
        items.sort_by(|a, b| {
            (&a.path, &a.key, &a.child_name).cmp(&(&b.path, &b.key, &b.child_name))
        });
        Self {
            input_digest: options.input_digest.clone(),
            family: Family::Code,
            items,
            files: all_files(snapshot),
            old_files: None,
        }
    }

    /// The input of the note family: the notes, and their headings and blocks.
    ///
    /// An external id that two notes carry is ignored: both notes get a path key.
    pub fn notes(snapshot: &Snapshot, options: &BindOptions) -> Self {
        fn record<'a>(d: &Declared<'a>) -> Option<&'a OutlineRecord> {
            d.entity.declaration.as_ref()?.outline.as_ref()
        }
        let all = declared(snapshot, true);
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for declared in &all {
            if let Some(note) = record(declared)
                && let (Some(id), OutlineKind::Document) = (&note.external_id, note.kind)
            {
                *counts.entry(id).or_default() += 1;
            }
        }
        let mut items = Vec::new();
        let mut files = BTreeMap::new();
        for doc in all.chunk_by(|a, b| a.path == b.path) {
            let notes: Vec<(&Declared<'_>, &OutlineRecord)> = doc
                .iter()
                .filter_map(|d| record(d).map(|n| (d, n)))
                .collect();
            let Some((own, note)) = notes.iter().find(|(_, n)| n.kind == OutlineKind::Document)
            else {
                continue;
            };
            let path = own.path;
            files.insert(path.to_owned(), own.sha256.map(str::to_owned));
            let external_id = note
                .external_id
                .as_deref()
                .filter(|id| counts.get(id) == Some(&1));
            let key = note_key(external_id, path);
            items.push(Item {
                key: key.clone(),
                kind: EntityKind::Note,
                symbol: Some(own.symbol.to_owned()),
                path: path.to_owned(),
                also_in: Vec::new(),
                name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                container: String::new(),
                sig_digest: None,
                body_digest: own.sha256.map(str::to_owned),
                body_tokens: None,
                parent_key: None,
                child_name: None,
            });
            let mut seen: HashSet<String> = HashSet::new();
            for (declared, note) in &notes {
                let (kind, suffix, name, container) = match note.kind {
                    OutlineKind::Section => {
                        let (Some(text), Some(ordinal)) = (&note.text, note.ordinal) else {
                            continue;
                        };
                        (
                            EntityKind::Heading,
                            heading_suffix(&note.ancestors, text, ordinal),
                            text.clone(),
                            join_container(&note.ancestors),
                        )
                    }
                    OutlineKind::Block => {
                        let Some(id) = &note.block_id else { continue };
                        (
                            EntityKind::Block,
                            block_suffix(id),
                            block_suffix(id),
                            String::new(),
                        )
                    }
                    _ => continue,
                };
                // The first of two equal block ids wins, as it does in a link.
                if !seen.insert(format!("{}{SEP}{suffix}", kind.as_str())) {
                    continue;
                }
                items.push(Item {
                    key: String::new(),
                    kind,
                    symbol: Some(declared.symbol.to_owned()),
                    path: path.to_owned(),
                    also_in: Vec::new(),
                    name,
                    container,
                    sig_digest: None,
                    body_digest: note.section_digest.clone(),
                    body_tokens: note.section_tokens.map(i64::from),
                    parent_key: Some(key.clone()),
                    child_name: Some(suffix),
                });
            }
        }
        items.sort_by(|a, b| {
            (&a.path, &a.key, &a.child_name).cmp(&(&b.path, &b.key, &b.child_name))
        });
        Self {
            input_digest: options.input_digest.clone(),
            family: Family::Note,
            items,
            files,
            old_files: None,
        }
    }

    /// A digest of everything in the items that a rebinding reads or writes: the symbol, the
    /// path, the name, the container, and the digests. A change of the package version changes
    /// the symbol strings and so this digest, while the input digest of the facts can stay.
    pub fn items_digest(&self) -> String {
        let mut text = String::new();
        let mut field = |value: &str| {
            let _ = writeln!(text, "{}:{value}", value.len());
        };
        field(self.family.as_str());
        for item in &self.items {
            field(&item.key);
            field(item.kind.as_str());
            field(item.symbol.as_deref().unwrap_or(""));
            field(&item.path);
            field(&item.name);
            field(&item.container);
            field(item.sig_digest.as_deref().unwrap_or(""));
            field(item.body_digest.as_deref().unwrap_or(""));
            field(&item.body_tokens.map_or_else(String::new, |t| t.to_string()));
            field(item.parent_key.as_deref().unwrap_or(""));
            field(item.child_name.as_deref().unwrap_or(""));
        }
        Sha256::digest(text.as_bytes())
            .iter()
            .fold(String::with_capacity(64), |mut out, b| {
                let _ = write!(out, "{b:02x}");
                out
            })
    }
}
