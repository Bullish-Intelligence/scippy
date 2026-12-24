//! The tables of `pack.toml`, read into typed values.
//!
//! Each table rejects an unknown key. A value that the engine cannot use fails the load of the
//! pack, so no later stage checks a table again.

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;

/// A table or a value of `pack.toml` that the engine cannot use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableError(pub String);

impl std::fmt::Display for TableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TableError {}

fn bad(message: impl Into<String>) -> TableError {
    TableError(message.into())
}

/// The arguments of a written type that an operation yields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    All,
    Nth(usize),
}

impl Pick {
    fn parse(text: &str) -> Result<Self, TableError> {
        match text {
            "*" => Ok(Self::All),
            n => n
                .parse()
                .map(Self::Nth)
                .map_err(|_| bad(format!("`{n}` is not `*` or an argument number"))),
        }
    }
}

/// The order of the base classes. A pack that says nothing gets the C3 order with no fallback.
fn class_order(
    order: Option<RawClassOrder>,
    inconsistent: Option<RawInconsistent>,
) -> Result<ClassOrder, TableError> {
    match (order.unwrap_or(RawClassOrder::C3), inconsistent) {
        (RawClassOrder::C3, None | Some(RawInconsistent::NoOrder)) => {
            Ok(ClassOrder::Linear(Inconsistent::NoOrder))
        }
        (RawClassOrder::C3, Some(RawInconsistent::DepthFirst)) => {
            Ok(ClassOrder::Linear(Inconsistent::DepthFirst))
        }
        (RawClassOrder::DepthFirst, None) => Ok(ClassOrder::DepthFirst),
        (RawClassOrder::DepthFirst, Some(_)) => {
            Err(bad("types.inconsistent_order needs class_order = \"c3\""))
        }
    }
}

fn picks(raw: BTreeMap<String, String>) -> Result<BTreeMap<String, Pick>, TableError> {
    raw.into_iter()
        .map(|(name, spec)| match Pick::parse(&spec) {
            Ok(pick) => Ok((name, pick)),
            Err(e) => Err(bad(format!("{name}: {e}"))),
        })
        .collect()
}

/// Names that the type layer reads. The engine knows no language: a pack gives every name.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawTypes {
    constructor: Option<String>,
    #[serde(default)]
    self_names: Vec<String>,
    #[serde(default)]
    super_names: Vec<String>,
    #[serde(default)]
    ignore_bases: Vec<String>,
    #[serde(default)]
    class_wrappers: Vec<String>,
    #[serde(default)]
    enter: Vec<String>,
    #[serde(default)]
    iter_methods: Vec<String>,
    glob_private: Option<String>,
    class_order: Option<RawClassOrder>,
    inconsistent_order: Option<RawInconsistent>,
    #[serde(default)]
    tuples: Vec<String>,
    #[serde(default)]
    wrappers: BTreeMap<String, String>,
    #[serde(default)]
    iterate: BTreeMap<String, String>,
    #[serde(default)]
    index: BTreeMap<String, String>,
    packing: Option<RawPacking>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum RawClassOrder {
    C3,
    DepthFirst,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum RawInconsistent {
    NoOrder,
    DepthFirst,
}

/// What the order of the base classes does when no consistent order exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inconsistent {
    /// The class has no order, and a lookup in it fails.
    NoOrder,
    /// The order is the depth-first, left-to-right order, with each class once.
    DepthFirst,
}

/// How a class finds a member in its base classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClassOrder {
    /// The C3 linearization: each class before its bases, and the bases in the order of the list.
    Linear(Inconsistent),
    /// The depth-first, left-to-right order, with each class once.
    DepthFirst,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPacking {
    positional: String,
    keyword: String,
    keys: String,
}

/// The written types of the parameters that collect the extra arguments of a call.
#[derive(Debug)]
pub(crate) struct PackingNames {
    /// The container type of the extra positional arguments.
    pub positional: String,
    /// The container type of the extra keyword arguments.
    pub keyword: String,
    /// The type of the keys of the keyword container.
    pub keys: String,
}

#[derive(Debug)]
pub(crate) struct TypeTable {
    /// The member that builds an instance.
    pub constructor: Option<String>,
    /// Names that mean the type that holds the code.
    pub self_names: Vec<String>,
    /// The call that names the bases of the type that holds the code.
    pub super_names: Vec<String>,
    /// Base names that add no members that matter.
    pub ignore_bases: Vec<String>,
    /// Written wrappers that pass their argument through, such as an optional type.
    pub wrappers: BTreeMap<String, Pick>,
    /// Written wrappers that name the class itself, not its instances.
    pub class_wrappers: Vec<String>,
    /// Containers: the arguments that a loop yields.
    pub iterate: BTreeMap<String, Pick>,
    /// Containers: the arguments that an index yields.
    pub index: BTreeMap<String, Pick>,
    /// Containers that hold one type for each position.
    pub tuples: Vec<String>,
    /// Members that a `with` block calls.
    pub enter: Vec<String>,
    /// Members that a `for` loop calls.
    pub iter_methods: Vec<String>,
    /// A star import skips names that start with this text.
    pub glob_private: Option<String>,
    pub class_order: ClassOrder,
    pub packing: Option<PackingNames>,
}

impl TryFrom<RawTypes> for TypeTable {
    type Error = TableError;

    fn try_from(raw: RawTypes) -> Result<Self, TableError> {
        Ok(Self {
            constructor: raw.constructor,
            self_names: raw.self_names,
            super_names: raw.super_names,
            ignore_bases: raw.ignore_bases,
            wrappers: picks(raw.wrappers).map_err(|e| bad(format!("types.wrappers {e}")))?,
            class_wrappers: raw.class_wrappers,
            iterate: picks(raw.iterate).map_err(|e| bad(format!("types.iterate {e}")))?,
            index: picks(raw.index).map_err(|e| bad(format!("types.index {e}")))?,
            tuples: raw.tuples,
            enter: raw.enter,
            iter_methods: raw.iter_methods,
            glob_private: raw.glob_private,
            class_order: class_order(raw.class_order, raw.inconsistent_order)?,
            packing: raw.packing.map(|p| PackingNames {
                positional: p.positional,
                keyword: p.keyword,
                keys: p.keys,
            }),
        })
    }
}

/// One step of a module lookup. A pack lists the steps in the order that it tries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Step {
    /// The first segment names something outside the project.
    External,
    /// The roots that the project declares, and the implicit roots.
    Roots,
    /// The directory above the package of the importing file, as for a script. A name that
    /// a manifest lists as a dependency never matches here.
    PackageParent,
}

/// A path in a manifest. `*` stands for each item of a list or each value of a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyPath(pub Vec<Segment>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Segment {
    Key(String),
    Each,
}

impl KeyPath {
    fn parse(text: &str) -> Result<Self, TableError> {
        if text.is_empty() {
            return Err(bad("a manifest key path is empty"));
        }
        let segments = text
            .split('.')
            .map(|s| match s {
                "" => Err(bad(format!("the key path `{text}` has an empty segment"))),
                "*" => Ok(Segment::Each),
                key => Ok(Segment::Key(key.to_owned())),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self(segments))
    }
}

fn key_paths(raw: Vec<String>) -> Result<Vec<KeyPath>, TableError> {
    raw.iter().map(|t| KeyPath::parse(t)).collect()
}

/// The nodes through which a target binds names.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawTargets {
    containers: Vec<String>,
    leaf: String,
}

#[derive(Debug)]
pub(crate) struct Targets {
    /// The kinds of the nodes that hold other targets: a tuple, a list, a starred name.
    pub containers: Vec<String>,
    /// The kind of the node that is one name.
    pub leaf: String,
}

impl TryFrom<RawTargets> for Targets {
    type Error = TableError;

    fn try_from(raw: RawTargets) -> Result<Self, TableError> {
        if raw.leaf.is_empty() || raw.containers.iter().any(String::is_empty) {
            return Err(bad("targets names an empty kind"));
        }
        Ok(Self {
            containers: raw.containers,
            leaf: raw.leaf,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawPaths {
    separator: String,
    climb: String,
    templates: Vec<String>,
    package_file: String,
    steps: Vec<Step>,
    #[serde(default)]
    external: Vec<String>,
    #[serde(default)]
    implicit_roots: Vec<String>,
    #[serde(default)]
    manifests: Vec<RawManifest>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    file: String,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default)]
    package_parents: Vec<String>,
    #[serde(default)]
    dependencies: Vec<String>,
}

/// A file name template with one `{path}` place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Template {
    pub before: String,
    pub after: String,
}

impl Template {
    fn parse(text: &str) -> Result<Self, TableError> {
        match text.split("{path}").collect::<Vec<_>>().as_slice() {
            [before, after] => Ok(Self {
                before: (*before).to_owned(),
                after: (*after).to_owned(),
            }),
            _ => Err(bad(format!("the template `{text}` needs one {{path}}"))),
        }
    }

    pub fn fill(&self, path: &str) -> String {
        format!("{}{}{}", self.before, path, self.after)
    }
}

/// A manifest that declares where the packages of a project lie.
#[derive(Debug)]
pub(crate) struct ManifestSpec {
    pub file: String,
    /// Values are directories, relative to the directory of the manifest.
    pub roots: Vec<KeyPath>,
    /// Values are paths of packages. The directory above a package is a root.
    pub package_parents: Vec<KeyPath>,
    /// Values are dependencies: a list of requirement texts, or a table with the names as keys.
    pub dependencies: Vec<KeyPath>,
}

/// How a module path becomes a file.
#[derive(Debug)]
pub(crate) struct PathTable {
    /// Splits a module path into segments.
    pub separator: String,
    /// A module path that starts with this character climbs from the importing file.
    pub climb: char,
    /// The files that a module path can name, in the order of the search.
    pub templates: Vec<Template>,
    /// A directory that holds this file is a package, and the file is the module of the package.
    pub package_file: String,
    pub steps: Vec<Step>,
    /// Names that lie outside the project.
    pub external: HashSet<String>,
    /// Roots that need no declaration, relative to the project and to each manifest.
    pub implicit_roots: Vec<String>,
    pub manifests: Vec<ManifestSpec>,
}

impl TryFrom<RawPaths> for PathTable {
    type Error = TableError;

    fn try_from(raw: RawPaths) -> Result<Self, TableError> {
        let mut climb = raw.climb.chars();
        let climb = match (climb.next(), climb.next()) {
            (Some(c), None) => c,
            _ => return Err(bad("paths.climb is one character")),
        };
        if raw.separator.is_empty() || raw.templates.is_empty() || raw.steps.is_empty() {
            return Err(bad("paths needs a separator, templates, and steps"));
        }
        let mut seen = Vec::new();
        for step in &raw.steps {
            if seen.contains(step) {
                return Err(bad(format!("paths.steps names {step:?} twice")));
            }
            seen.push(*step);
        }
        let manifests = raw
            .manifests
            .into_iter()
            .map(|m| {
                Ok(ManifestSpec {
                    file: m.file,
                    roots: key_paths(m.roots)?,
                    package_parents: key_paths(m.package_parents)?,
                    dependencies: key_paths(m.dependencies)?,
                })
            })
            .collect::<Result<_, TableError>>()?;
        Ok(Self {
            separator: raw.separator,
            climb,
            templates: raw
                .templates
                .iter()
                .map(|t| Template::parse(t))
                .collect::<Result<_, _>>()?,
            package_file: raw.package_file,
            steps: raw.steps,
            external: raw.external.into_iter().collect(),
            implicit_roots: raw.implicit_roots,
            manifests,
        })
    }
}
