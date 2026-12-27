//! A manifest as a document: one tree of keys and values. A manifest in TOML is its own document.
//! For another format the pack gives a grammar and a query that say which text goes under which
//! key. So one set of key paths works on every format, and one reader makes each document.

use std::collections::{BTreeMap, HashSet};

use scippy_model::ProjectRelativePath;

use crate::pack::Pack;
use crate::roots::dir_of;
use crate::syntax::{Grammar, Query, Slot, Tree};
use crate::tables::ManifestSpec;

/// The document of one manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct ManifestDoc(pub(crate) toml::Value);

/// A manifest of the project: its folder, what the pack reads in it, and its document.
pub(crate) struct Document<'p> {
    pub home: String,
    pub spec: &'p ManifestSpec,
    pub value: toml::Value,
}

impl<'p> Document<'p> {
    /// The manifest at `path`: `None` when the pack has no table for it, and an error when it
    /// does not parse.
    pub fn read(
        pack: &'p Pack,
        path: &ProjectRelativePath,
        text: &str,
    ) -> Option<Result<Self, ()>> {
        let name = path.as_str().rsplit('/').next().unwrap_or("");
        let mut specs = pack.paths.as_ref()?.manifests.iter();
        let spec = specs.find(|m| m.file == name)?;
        let document = pack.manifest(path, text).map(|doc| Self {
            home: dir_of(path.as_str()).to_owned(),
            spec,
            value: doc.0,
        });
        Some(document.ok_or(()))
    }
}

/// Where the text of a capture goes in the document.
struct Field {
    slot: Slot,
    /// The key of the document.
    key: String,
    /// The key in a table of the list `key`. Without it, `key` holds the text itself.
    field: Option<String>,
}

/// The grammar and the query of a manifest that is not TOML.
///
/// A capture `@module` writes the text to the key `module`. The captures of one match with a dot,
/// such as `@require.name` and `@require.version`, write one table that the list `require` gets.
pub(crate) struct ManifestReader {
    grammar: Grammar,
    query: Query,
    fields: Vec<Field>,
}

impl ManifestReader {
    pub fn new(grammar: Grammar, text: &str) -> Result<Self, String> {
        let query = Query::compile(&grammar, text).map_err(|e| e.to_string())?;
        let mut fields = Vec::new();
        let (mut texts, mut lists) = (HashSet::new(), HashSet::new());
        for (slot, name) in query.slots() {
            let (key, field) = match name.split_once('.') {
                Some((key, field)) => (key, Some(field)),
                None => (name, None),
            };
            if field.is_some_and(|f| f.contains('.')) {
                return Err(format!("the capture @{name} has two dots"));
            }
            match field {
                Some(_) => lists.insert(key.to_owned()),
                None => texts.insert(key.to_owned()),
            };
            fields.push(Field {
                slot,
                key: key.to_owned(),
                field: field.map(str::to_owned),
            });
        }
        if let Some(key) = texts.intersection(&lists).next() {
            return Err(format!(
                "`{key}` is a text in one capture and a list in another"
            ));
        }
        Ok(Self {
            grammar,
            query,
            fields,
        })
    }

    /// The document of `text`, or `None` when the text does not parse. A key that two matches
    /// write keeps the first text.
    pub fn read(&self, text: &str) -> Option<ManifestDoc> {
        let tree = Tree::parse(&self.grammar, text).filter(|tree| !tree.has_error())?;
        let mut doc = toml::Table::new();
        let mut lists: BTreeMap<&str, Vec<toml::Value>> = BTreeMap::new();
        self.query.for_each_match(&tree, text, |found| {
            let mut records: BTreeMap<&str, toml::Table> = BTreeMap::new();
            for one in &self.fields {
                let Some(span) = found.first(one.slot) else {
                    continue;
                };
                let value =
                    toml::Value::from(unquoted(&text[span.start as usize..span.end as usize]));
                match &one.field {
                    Some(field) => {
                        let record = records.entry(&one.key).or_default();
                        record.insert(field.clone(), value);
                    }
                    None => {
                        doc.entry(one.key.clone()).or_insert(value);
                    }
                }
            }
            for (key, record) in records {
                lists.entry(key).or_default().push(record.into());
            }
        });
        for (key, list) in lists {
            doc.insert(key.to_owned(), list.into());
        }
        Some(ManifestDoc(doc.into()))
    }
}

/// A string that a format writes in quotes is the text inside them.
fn unquoted(text: &str) -> &str {
    ['"', '`']
        .iter()
        .find_map(|&q| text.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or(text)
}
