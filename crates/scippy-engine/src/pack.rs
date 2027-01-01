//! A language pack: a table (`pack.toml`) and query files.
//!
//! [`Pack::load`] is the one way to make a pack. It fails when the grammar is unknown, a query
//! does not compile, a capture or a setting is outside the closed list, a pattern does not state
//! one rule, or a table holds a key or a value that the engine cannot use. A pack that loaded
//! holds no error that a later stage must check.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use scippy_model::{DeclKind, ProjectRelativePath};
use serde::Deserialize;

use crate::assemble::assemble;
use crate::builtins::BuiltinClasses;
use crate::capture::{Rule, rules_of};
use crate::extract::extract;
use crate::manifest::{ManifestDoc, ManifestReader};
use crate::mirror::MirrorTable;
use crate::native::{ExportTable, RawExports};
use crate::symbols::{RawSymbols, SymbolTable};
use crate::syntax::{Grammar, Match, Query, Tree};
use crate::tables::{ImportTree, ModuleTable, PathTable, TableError, Targets, TypeTable};
use crate::units::UnitTable;

/// The grammars that a caller offers to the packs, by name.
#[derive(Clone, Default)]
pub struct Grammars(HashMap<String, Grammar>);

impl Grammars {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, name: &str, grammar: Grammar) -> Self {
        self.0.insert(name.to_owned(), grammar);
        self
    }
}

/// The text of a pack: the table and the query files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackSource {
    pub table: String,
    /// File name and text of each query file.
    pub queries: Vec<(String, String)>,
    /// A source file of the language that declares its built-in classes with their members.
    pub builtin_classes: Option<String>,
}

impl PackSource {
    /// Read `pack.toml`, every `.scm` file of a folder, and the file that `names.class_file` names.
    pub fn read_dir(dir: &Path) -> std::io::Result<Self> {
        let table = std::fs::read_to_string(dir.join("pack.toml"))?;
        let mut queries = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "scm") {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                let text = std::fs::read_to_string(&path)?;
                queries.extend(name.map(|n| (n, text)));
            }
        }
        queries.sort();
        // A table that does not parse is an error of `Pack::load`.
        let class_file = toml::from_str::<toml::Table>(&table)
            .ok()
            .and_then(|t| Some(t.get("names")?.get("class_file")?.as_str()?.to_owned()));
        let builtin_classes = class_file
            .map(|file| std::fs::read_to_string(dir.join(file)))
            .transpose()?;
        Ok(Self {
            table,
            queries,
            builtin_classes,
        })
    }
}

/// Why a pack does not load.
#[derive(Debug)]
pub enum PackError {
    /// `pack.toml` is not valid TOML, or holds an unknown key, or a key of the wrong type.
    Table(String),
    /// A table holds a value that the engine cannot use.
    Value(TableError),
    /// The pack names a grammar that the caller did not offer.
    UnknownGrammar(String),
    /// The grammar that the pack names is rejected by the runtime.
    Grammar(crate::syntax::GrammarError),
    /// `pack.queries` names a file that the source does not hold.
    MissingQuery(String),
    /// The source holds a query file that `pack.queries` does not name.
    UnlistedQuery(String),
    /// A query does not compile.
    Query { file: String, message: String },
    /// A capture, a setting, or a pattern breaks the rules of the query vocabulary.
    Rule { file: String, message: String },
    /// The queries and the tables do not fit together.
    Mismatch(&'static str),
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Table(m) => write!(f, "pack.toml: {m}"),
            Self::Value(e) => write!(f, "pack.toml: {e}"),
            Self::UnknownGrammar(g) => write!(f, "no grammar named {g:?}"),
            Self::Grammar(e) => write!(f, "{e}"),
            Self::MissingQuery(q) => {
                write!(f, "pack.queries names {q}, which the pack does not hold")
            }
            Self::UnlistedQuery(q) => {
                write!(f, "the pack holds {q}, which pack.queries does not name")
            }
            Self::Query { file, message } | Self::Rule { file, message } => {
                write!(f, "{file}: {message}")
            }
            Self::Mismatch(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for PackError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPack {
    pack: RawMeta,
    #[serde(default)]
    names: RawNames,
    #[serde(default)]
    types: crate::tables::RawTypes,
    #[serde(default)]
    symbols: RawSymbols,
    #[serde(default)]
    namespaces: RawNamespaces,
    paths: Option<crate::tables::RawPaths>,
    targets: Option<crate::tables::RawTargets>,
    #[serde(rename = "import-tree")]
    import_tree: Option<ImportTree>,
    modules: Option<ModuleTable>,
    unit: Option<UnitTable>,
    exports: Option<RawExports>,
    mirror: Option<MirrorTable>,
    macros: Option<crate::macros::RawMacros>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMeta {
    id: String,
    /// The name of the language for a reader.
    name: String,
    grammar: String,
    extensions: Vec<String>,
    #[serde(default)]
    skip_dirs: Vec<String>,
    /// A file or folder whose name starts with one of these is no part of the project.
    #[serde(default)]
    skip_prefixes: Vec<String>,
    queries: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNamespaces {
    #[serde(default)]
    split_types: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNames {
    #[serde(default)]
    builtins: RawBuiltins,
    /// The built-in class that a class with no written base derives from.
    root_class: Option<String>,
    /// The file that declares the built-in classes, for [`PackSource::read_dir`].
    #[serde(rename = "class_file")]
    _class_file: Option<String>,
}

/// The names that need no declaration, by what they are.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBuiltins {
    #[serde(default)]
    class: Vec<String>,
    #[serde(default)]
    function: Vec<String>,
    #[serde(default)]
    variable: Vec<String>,
}

impl RawBuiltins {
    /// The kind of each name. A name in two lists is an error.
    fn by_name(self) -> Result<HashMap<String, DeclKind>, PackError> {
        let mut kinds = HashMap::new();
        for (kind, names) in [
            (DeclKind::Class, self.class),
            (DeclKind::Function, self.function),
            (DeclKind::Variable, self.variable),
        ] {
            for name in names {
                if kinds.insert(name.clone(), kind).is_some() {
                    return Err(PackError::Value(TableError(format!(
                        "names.builtins lists {name} twice"
                    ))));
                }
            }
        }
        Ok(kinds)
    }
}

/// The query files of a pack, compiled as one query: matching walks the tree of a text once,
/// however many files the pack has.
pub(crate) struct Queries {
    query: Query,
    /// The rule of each pattern.
    pub rules: Vec<Rule>,
    /// The query file of each pattern, by its place in `pack.queries`.
    file_of: Vec<usize>,
    files: usize,
}

impl Queries {
    /// Call `each` for every match in `tree` of `text`, which starts at `offset` of a larger
    /// text. The matches of one query file come together, in the order of `pack.queries`.
    pub fn for_each_match(
        &self,
        tree: &Tree,
        text: &str,
        offset: u32,
        mut each: impl FnMut(&Rule, Match),
    ) {
        let mut of_file: Vec<Vec<Match>> = (0..self.files).map(|_| Vec::new()).collect();
        self.query.for_each_match_at(tree, text, offset, |m| {
            of_file[self.file_of[m.pattern]].push(m);
        });
        for found in of_file.into_iter().flatten() {
            each(&self.rules[found.pattern], found);
        }
    }
}

/// What a pack does with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// The pack parses the file as source.
    Source,
    /// The pack reads the file to learn where the packages of the project lie.
    Manifest,
}

pub struct Pack {
    id: String,
    name: String,
    pub(crate) grammar: Grammar,
    extensions: Vec<String>,
    skip_dirs: HashSet<String>,
    skip_prefixes: Vec<String>,
    pub(crate) queries: Queries,
    pub(crate) builtins: HashMap<String, DeclKind>,
    pub(crate) builtin_classes: BuiltinClasses,
    pub(crate) types: TypeTable,
    pub(crate) symbols: SymbolTable,
    pub(crate) split_types: bool,
    pub(crate) paths: Option<PathTable>,
    /// The readers of the manifests that are not TOML, by file name.
    manifest_readers: HashMap<String, ManifestReader>,
    pub(crate) targets: Option<Targets>,
    pub(crate) import_tree: Option<ImportTree>,
    /// The macros whose arguments are code.
    pub(crate) macros: Option<crate::macros::Macros>,
    /// The modules of the language form a tree that the code declares. A path walks that tree.
    pub(crate) modules: Option<ModuleTable>,
    /// Several files make one unit of top-level names. Without it each file is one.
    pub(crate) unit: Option<UnitTable>,
    /// What the code of the language gives to another one as a native module.
    pub(crate) exports: Option<ExportTable>,
    /// How a native module is written in the language.
    pub(crate) mirror: Option<MirrorTable>,
}

impl Pack {
    pub fn load(source: &PackSource, grammars: &Grammars) -> Result<Self, PackError> {
        let raw: RawPack =
            toml::from_str(&source.table).map_err(|e| PackError::Table(e.to_string()))?;
        let grammar = grammars
            .0
            .get(&raw.pack.grammar)
            .ok_or_else(|| PackError::UnknownGrammar(raw.pack.grammar.clone()))?
            .clone();
        grammar
            .check(&raw.pack.id, &raw.pack.grammar, "compiled-in")
            .map_err(PackError::Grammar)?;
        let (manifest_readers, manifest_queries) = load_manifest_readers(
            raw.paths.as_ref(),
            raw.exports.as_ref(),
            &source.queries,
            grammars,
            &raw.pack.id,
        )?;
        let manifest_queries: HashSet<String> =
            manifest_queries.into_iter().map(str::to_owned).collect();
        let exports = raw
            .exports
            .map(|exports| load_exports(exports, &source.queries, &grammar))
            .transpose()?;
        let queries = load_queries(
            &raw.pack.queries,
            &source.queries,
            &manifest_queries,
            &grammar,
        )?;
        let types = TypeTable::try_from(raw.types).map_err(PackError::Value)?;
        let paths = raw
            .paths
            .map(PathTable::try_from)
            .transpose()
            .map_err(PackError::Value)?;
        let targets = raw
            .targets
            .map(Targets::try_from)
            .transpose()
            .map_err(PackError::Value)?;
        let root_class = raw.names.root_class;
        let mut pack = Self {
            symbols: SymbolTable::new(raw.symbols, &raw.pack.id).map_err(PackError::Value)?,
            id: raw.pack.id,
            name: raw.pack.name,
            grammar,
            extensions: raw.pack.extensions,
            skip_dirs: raw.pack.skip_dirs.into_iter().collect(),
            skip_prefixes: raw.pack.skip_prefixes,
            queries,
            builtins: raw.names.builtins.by_name()?,
            builtin_classes: BuiltinClasses::default(),
            types,
            split_types: raw.namespaces.split_types,
            paths,
            manifest_readers,
            targets,
            import_tree: raw.import_tree,
            modules: raw.modules,
            unit: raw.unit,
            exports,
            mirror: raw.mirror,
            macros: None,
        };
        if let Some(raw) = raw.macros {
            let macros = crate::macros::Macros::new(&pack.grammar, raw)
                .map_err(|_| PackError::Mismatch("the query of [macros] does not compile"))?;
            pack.macros = Some(macros);
        }
        pack.check_fit()?;
        if let Some(text) = &source.builtin_classes {
            let tree = Tree::parse(&pack.grammar, text)
                .filter(|tree| !tree.has_error())
                .ok_or(PackError::Mismatch(
                    "the file of the built-in classes does not parse",
                ))?;
            let facts = assemble(
                text,
                extract(&pack, &tree, text, &[]),
                &tree,
                pack.split_types,
            );
            pack.builtin_classes = BuiltinClasses::of(&facts, root_class);
        }
        Ok(pack)
    }

    /// The document of the manifest at `path`, or `None` when the text does not parse. This is
    /// the one reader of every manifest.
    pub fn manifest(&self, path: &ProjectRelativePath, text: &str) -> Option<ManifestDoc> {
        let name = path.as_str().rsplit('/').next().unwrap_or("");
        match self.manifest_readers.get(name) {
            Some(reader) => reader.read(text),
            None => toml::from_str(text).ok().map(ManifestDoc),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name of the language.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The code of the language can give native modules to another one.
    pub fn builds_natives(&self) -> bool {
        self.exports.is_some()
    }

    /// The `[symbols]` table of the pack.
    pub fn symbols(&self) -> &SymbolTable {
        &self.symbols
    }

    /// What the pack does with the file at `path`, or `None` when it ignores the file.
    pub fn claims(&self, path: &ProjectRelativePath) -> Option<Claim> {
        self.claims_name(path.as_str().rsplit('/').next().unwrap_or(""))
    }

    /// What the pack does with a file of this name. An ending alone is no name of a source file.
    pub fn claims_name(&self, name: &str) -> Option<Claim> {
        if self.manifests().any(|m| m == name) {
            Some(Claim::Manifest)
        } else if self.source_stem(name).is_some_and(|stem| !stem.is_empty()) {
            Some(Claim::Source)
        } else {
            None
        }
    }

    /// The name of a source file without its ending.
    pub(crate) fn source_stem<'n>(&self, name: &'n str) -> Option<&'n str> {
        self.extensions
            .iter()
            .find_map(|e| name.strip_suffix(e.as_str()))
    }

    /// The pack never looks inside a folder of this name, and takes no file or folder whose
    /// name starts with one of the skipped prefixes.
    pub fn skips(&self, name: &str) -> bool {
        self.skip_dirs.contains(name)
            || self
                .skip_prefixes
                .iter()
                .any(|p| name.starts_with(p.as_str()))
    }

    /// The names of the manifests that the pack reads.
    fn manifests(&self) -> impl Iterator<Item = &str> {
        let tables = self.paths.iter().flat_map(|p| &p.manifests);
        let builds = self.exports.iter().flat_map(|e| &e.builds);
        let builds = builds.map(|b| b.manifest.as_str());
        tables.map(|m| m.file.as_str()).chain(builds)
    }

    fn rules(&self) -> impl Iterator<Item = &Rule> {
        self.queries.rules.iter()
    }

    /// The tables must hold what the rules of the queries need.
    fn check_fit(&self) -> Result<(), PackError> {
        let imports = self.rules().any(|r| {
            matches!(
                r,
                Rule::Import(_)
                    | Rule::Glob { .. }
                    | Rule::PathSegment { .. }
                    | Rule::ImportTree(_)
                    | Rule::ModuleFile { .. }
            )
        });
        if imports && self.paths.is_none() {
            return Err(PackError::Mismatch(
                "the queries import modules, and the pack has no [paths]",
            ));
        }
        if self.targets.is_none() && self.rules().any(|r| matches!(r, Rule::Binds(_))) {
            return Err(PackError::Mismatch(
                "the queries bind targets, and the pack has no [targets]",
            ));
        }
        if self.import_tree.is_none() && self.rules().any(|r| matches!(r, Rule::ImportTree(_))) {
            return Err(PackError::Mismatch(
                "the queries import trees of paths, and the pack has no [import-tree]",
            ));
        }
        let of_modules = |r: &Rule| {
            matches!(
                r,
                Rule::Scoped(_) | Rule::ModuleFile { .. } | Rule::Extension { .. }
            )
        };
        if self.modules.is_none() && self.rules().any(of_modules) {
            return Err(PackError::Mismatch(
                "the queries walk a tree of modules, and the pack has no [modules]",
            ));
        }
        if self.unit.is_none() && self.rules().any(|r| matches!(r, Rule::UnitName(_))) {
            return Err(PackError::Mismatch(
                "the queries name units, and the pack has no [unit]",
            ));
        }
        let templates = self.paths.as_ref().map(|p| p.templates.len());
        if self.unit.is_none() && templates == Some(0) {
            return Err(PackError::Mismatch(
                "paths.templates is empty, and the pack has no [unit] of = \"folder\"",
            ));
        }
        if let Some(manifest) = self.symbols.manifest()
            && !self.manifests().any(|m| m == manifest)
        {
            return Err(PackError::Mismatch(
                "symbols.project.manifest is no file of [[paths.manifests]]",
            ));
        }
        let packing = self
            .rules()
            .any(|r| matches!(r, Rule::Definition(d) if d.packing.is_some()));
        if packing && self.types.packing.is_none() {
            return Err(PackError::Mismatch(
                "the queries set definition.packing, and the pack has no [types.packing]",
            ));
        }
        Ok(())
    }
}

/// The reader of each manifest that has a grammar, and the query files that the readers use.
fn load_manifest_readers<'r>(
    paths: Option<&'r crate::tables::RawPaths>,
    exports: Option<&'r RawExports>,
    held: &[(String, String)],
    grammars: &Grammars,
    pack: &str,
) -> Result<(HashMap<String, ManifestReader>, HashSet<&'r str>), PackError> {
    let mut readers = HashMap::new();
    let mut queries = HashSet::new();
    let names = paths.map_or(Ok(Vec::new()), |p| p.readers());
    let mut names = names.map_err(PackError::Value)?;
    for build in exports.iter().flat_map(|e| &e.builds) {
        if let (Some(grammar), Some(query)) = (&build.grammar, &build.query) {
            names.push(crate::tables::ReaderNames {
                file: &build.manifest,
                grammar,
                query,
            });
        }
    }
    // The query of the exports is no query of the sources either.
    queries.extend(exports.map(|e| e.query.as_str()));
    for names in names {
        let grammar = grammars
            .0
            .get(names.grammar)
            .ok_or_else(|| PackError::UnknownGrammar(names.grammar.to_owned()))?;
        grammar
            .check(pack, names.grammar, "compiled-in")
            .map_err(PackError::Grammar)?;
        let (file, text) = held
            .iter()
            .find(|(n, _)| n == names.query)
            .ok_or_else(|| PackError::MissingQuery(names.query.to_owned()))?;
        let reader =
            ManifestReader::new(grammar.clone(), text).map_err(|message| PackError::Query {
                file: file.clone(),
                message,
            })?;
        readers.insert(names.file.to_owned(), reader);
        queries.insert(names.query);
    }
    Ok((readers, queries))
}

fn load_exports(
    raw: RawExports,
    held: &[(String, String)],
    grammar: &Grammar,
) -> Result<ExportTable, PackError> {
    let (_, query) = held
        .iter()
        .find(|(name, _)| *name == raw.query)
        .ok_or_else(|| PackError::MissingQuery(raw.query.clone()))?;
    ExportTable::load(raw, grammar, query).map_err(PackError::Value)
}

fn load_queries(
    listed: &[String],
    held: &[(String, String)],
    of_manifests: &HashSet<String>,
    grammar: &Grammar,
) -> Result<Queries, PackError> {
    let names: BTreeSet<&str> = listed.iter().map(String::as_str).collect();
    let unlisted = |n: &str| !names.contains(n) && !of_manifests.contains(n);
    if let Some((name, _)) = held.iter().find(|(n, _)| unlisted(n)) {
        return Err(PackError::UnlistedQuery(name.clone()));
    }
    let mut files = Vec::with_capacity(listed.len());
    let mut all = String::new();
    let mut ends = Vec::with_capacity(listed.len());
    for name in listed {
        let (_, text) = held
            .iter()
            .find(|(n, _)| n == name)
            .ok_or_else(|| PackError::MissingQuery(name.clone()))?;
        files.push((name, text));
        all.push_str(text);
        all.push('\n');
        ends.push(all.len());
    }
    let (query, rules) = match compile(grammar, "the query files", &all) {
        Ok(compiled) => compiled,
        // The file alone gives the name, the line and the number of the pattern.
        Err(of_all) => {
            for (name, text) in files {
                compile(grammar, name, text)?;
            }
            return Err(of_all);
        }
    };
    let file_of = (0..query.pattern_count())
        .map(|p| ends.partition_point(|end| *end <= query.pattern_start(p)))
        .collect();
    Ok(Queries {
        query,
        rules,
        file_of,
        files: ends.len(),
    })
}

/// A query with the rule of each of its patterns. An error names `file`.
fn compile(grammar: &Grammar, file: &str, text: &str) -> Result<(Query, Vec<Rule>), PackError> {
    let query = Query::compile(grammar, text).map_err(|e| PackError::Query {
        file: file.to_owned(),
        message: e.to_string(),
    })?;
    let rules = rules_of(&query).map_err(|e| PackError::Rule {
        file: file.to_owned(),
        message: e.to_string(),
    })?;
    Ok((query, rules))
}
