//! The `[exports]` table of a pack, with its query.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use super::collect::{NativeRule, rules};
use crate::syntax::{Grammar, Query};
use crate::tables::{KeyPath, TableError};

/// What a wrapper of a result type does to the type inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Wrapper {
    /// The value is what the wrapper holds.
    Value,
    /// The value can be absent.
    Optional,
    List,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawExports {
    pub query: String,
    #[serde(default)]
    wrappers: HashMap<String, Wrapper>,
    raw_prefix: Option<String>,
    getter_prefix: Option<String>,
    setter_prefix: Option<String>,
    #[serde(default)]
    pub builds: Vec<RawBuild>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawBuild {
    /// The name of the manifest file.
    pub manifest: String,
    /// The grammar and the query of a manifest that is not TOML.
    pub grammar: Option<String>,
    pub query: Option<String>,
    at: String,
    also_when: Option<RawWhen>,
    name: String,
    #[serde(rename = "crate")]
    krate: Option<String>,
    source: Option<String>,
    #[serde(default)]
    library_name: bool,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWhen {
    key: String,
    is: String,
}

/// One way a manifest names a module.
pub(crate) struct BuildSpec {
    pub manifest: String,
    /// The table or the list of tables that name modules.
    pub at: KeyPath,
    /// The manifest builds a module also without `at`, when this key holds this text.
    pub also_when: Option<(KeyPath, String)>,
    pub name: String,
    pub krate: Option<String>,
    pub source: Option<String>,
    pub library_name: bool,
}

/// The query of the exports with the rule of each of its patterns.
pub(crate) struct Compiled {
    pub query: Query,
    pub rules: Vec<NativeRule>,
}

pub(crate) struct ExportTable {
    /// The query is compiled when a project first has a native module: a project without one does
    /// not pay for it.
    text: String,
    grammar: Grammar,
    compiled: OnceLock<Compiled>,
    pub wrappers: HashMap<String, Wrapper>,
    /// The mark of a name that is a keyword of the language, as `r#type`.
    pub raw_prefix: Option<String>,
    pub getter_prefix: Option<String>,
    pub setter_prefix: Option<String>,
    pub builds: Vec<BuildSpec>,
}

impl ExportTable {
    pub fn load(raw: RawExports, grammar: &Grammar, query: &str) -> Result<Self, TableError> {
        let builds = raw.builds.into_iter().map(|b| {
            let when = b.also_when;
            Ok(BuildSpec {
                manifest: b.manifest,
                at: KeyPath::parse(&b.at)?,
                also_when: when
                    .map(|w| Ok::<_, TableError>((KeyPath::parse(&w.key)?, w.is)))
                    .transpose()?,
                name: b.name,
                krate: b.krate,
                source: b.source,
                library_name: b.library_name,
            })
        });
        Ok(Self {
            text: query.to_owned(),
            grammar: grammar.clone(),
            compiled: OnceLock::new(),
            wrappers: raw.wrappers,
            raw_prefix: raw.raw_prefix,
            getter_prefix: raw.getter_prefix,
            setter_prefix: raw.setter_prefix,
            builds: builds.collect::<Result<_, TableError>>()?,
        })
    }

    /// # Panics
    ///
    /// When the query of the pack does not compile. The tests compile that of each pack.
    pub fn compiled(&self) -> &Compiled {
        self.compiled.get_or_init(|| {
            let query = Query::compile(&self.grammar, &self.text);
            let query = query.unwrap_or_else(|e| panic!("exports.query: {e}"));
            let rules = rules(&query).unwrap_or_else(|e| panic!("exports.query: {e}"));
            Compiled { query, rules }
        })
    }

    /// A name as the code means it.
    pub fn plain_name<'t>(&self, name: &'t str) -> &'t str {
        let prefix = self.raw_prefix.as_deref();
        prefix.and_then(|p| name.strip_prefix(p)).unwrap_or(name)
    }
}
