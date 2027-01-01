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
        (RawClassOrder::Breadth, None) => Ok(ClassOrder::Breadth),
        (RawClassOrder::DepthFirst | RawClassOrder::Breadth, Some(_)) => {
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
    base_members: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    prelude: BTreeMap<String, String>,
    #[serde(default)]
    pointers: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    unwraps: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    keeps_type: Vec<String>,
    #[serde(default)]
    class_wrappers: Vec<String>,
    #[serde(default)]
    wrapping_builtins: Vec<String>,
    #[serde(default)]
    enter: Vec<String>,
    #[serde(default)]
    iter_methods: Vec<String>,
    glob_private: Option<String>,
    #[serde(default)]
    forms: BTreeMap<String, String>,
    #[serde(default)]
    standard: Vec<crate::patterns::RawStandard>,
    #[serde(default)]
    variants: BTreeMap<String, BTreeMap<String, usize>>,
    #[serde(default)]
    sliced: Vec<String>,
    #[serde(default)]
    position: String,
    #[serde(default)]
    capitalized_exports: bool,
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
    #[serde(default)]
    call: BTreeMap<String, String>,
    packing: Option<RawPacking>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum RawClassOrder {
    C3,
    DepthFirst,
    Breadth,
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
    /// Level by level. A member at the smallest depth wins, and several at one depth compete.
    Breadth,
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
    /// Base names outside the project whose members are known: they can declare no other name.
    /// One with no members adds nothing.
    pub base_members: BTreeMap<String, Vec<String>>,
    /// Written wrappers that pass their argument through, such as an optional type.
    pub wrappers: BTreeMap<String, Pick>,
    /// Built-in classes whose call gives what their argument is or does, not one of their
    /// instances.
    pub wrapping_builtins: Vec<String>,
    /// The path of each name that every module of a pack with a module tree has.
    pub prelude: BTreeMap<String, String>,
    /// The paths of the types that pass a member on to the value that they hold, each with the
    /// members that are its own.
    pub pointers: BTreeMap<String, Vec<String>>,
    /// The paths of the wrappers, each with the methods that take the value out. An expression
    /// that the queries mark as such takes it out too.
    pub unwraps: BTreeMap<String, Vec<String>>,
    /// Methods that give the type of their object, when its type declares no such method.
    pub keeps_type: Vec<String>,
    /// Written wrappers that name the class itself, not its instances.
    pub class_wrappers: Vec<String>,
    /// Containers: the arguments that a loop yields.
    pub iterate: BTreeMap<String, Pick>,
    /// Containers: the arguments that an index yields.
    pub index: BTreeMap<String, Pick>,
    /// Containers that code calls, such as the type of a function value: the arguments that a
    /// call yields.
    pub call: BTreeMap<String, Pick>,
    /// Containers that hold one type for each position.
    pub tuples: Vec<String>,
    /// Members that a `with` block calls.
    pub enter: Vec<String>,
    /// Members that a `for` loop calls.
    pub standard: BTreeMap<String, crate::patterns::Standard>,
    pub variants: BTreeMap<String, BTreeMap<String, usize>>,
    /// The types that an index can take a part of.
    pub sliced: Vec<String>,
    /// The type of an index that names one element.
    pub position: String,
    pub iter_methods: Vec<String>,
    /// A star import skips names that start with this text.
    pub glob_private: Option<String>,
    /// Only the names that start with an uppercase letter leave their module: a star import
    /// brings no other, and no other module names a field of such a name.
    pub capitalized_exports: bool,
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
            base_members: raw.base_members,
            wrappers: picks(raw.wrappers).map_err(|e| bad(format!("types.wrappers {e}")))?,
            prelude: raw.prelude,
            pointers: raw.pointers,
            unwraps: raw.unwraps,
            keeps_type: raw.keeps_type,
            class_wrappers: raw.class_wrappers,
            wrapping_builtins: raw.wrapping_builtins,
            iterate: picks(raw.iterate).map_err(|e| bad(format!("types.iterate {e}")))?,
            index: picks(raw.index).map_err(|e| bad(format!("types.index {e}")))?,
            call: picks(raw.call).map_err(|e| bad(format!("types.call {e}")))?,
            tuples: raw.tuples,
            enter: raw.enter,
            iter_methods: raw.iter_methods,
            standard: crate::patterns::standard(raw.standard, &raw.forms)
                .map_err(|e| bad(format!("types.standard {e}")))?,
            variants: raw.variants,
            sliced: raw.sliced,
            position: raw.position,
            glob_private: raw.glob_private,
            capitalized_exports: raw.capitalized_exports,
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
    pub(crate) fn parse(text: &str) -> Result<Self, TableError> {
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

pub(crate) fn key_paths(raw: Vec<String>) -> Result<Vec<KeyPath>, TableError> {
    raw.iter().map(|t| KeyPath::parse(t)).collect()
}

/// The nodes through which a target binds names.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawTargets {
    containers: Vec<String>,
    leaf: String,
    #[serde(default)]
    other_leaves: Vec<String>,
    #[serde(default)]
    skip: Vec<String>,
    #[serde(default)]
    uppercase_is_constant: bool,
    /// How a node takes a value apart.
    #[serde(default)]
    shapes: BTreeMap<String, Shape>,
    /// The nodes that stand for the positions that a pattern leaves out.
    #[serde(default)]
    rest: Vec<String>,
}

/// How a node of a pattern takes its value apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Shape {
    /// The names in it stand for the value itself.
    Same,
    /// The positions of a tuple, or the parameters of a closure.
    Tuple,
    /// The positions of the type or the variant in the field `type`.
    Parts,
    /// The fields of the type or the variant in the field `type`.
    Fields,
    /// One field of a record. The node that holds it reads it.
    Field,
}

#[derive(Debug)]
pub(crate) struct Targets {
    /// The kinds of the nodes that hold other targets: a tuple, a list, a starred name.
    pub containers: Vec<String>,
    /// The kinds of the nodes that are one name.
    pub leaves: Vec<String>,
    /// The fields of a container that hold no target, such as the type that a pattern tests.
    pub skip: Vec<String>,
    /// A name that starts with an uppercase letter is a constant that the target compares with.
    pub uppercase_is_constant: bool,
    pub shapes: BTreeMap<String, Shape>,
    pub rest: Vec<String>,
}

impl TryFrom<RawTargets> for Targets {
    type Error = TableError;

    fn try_from(raw: RawTargets) -> Result<Self, TableError> {
        let mut leaves = raw.other_leaves;
        leaves.push(raw.leaf);
        if leaves
            .iter()
            .chain(&raw.containers)
            .chain(&raw.skip)
            .any(String::is_empty)
        {
            return Err(bad("targets names an empty kind"));
        }
        Ok(Self {
            containers: raw.containers,
            leaves,
            skip: raw.skip,
            uppercase_is_constant: raw.uppercase_is_constant,
            shapes: raw.shapes,
            rest: raw.rest,
        })
    }
}

/// The kinds of the nodes of an import that holds a tree of paths. The nodes have the fields
/// `path`, `name`, `list`, and `alias`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportTree {
    /// A path of names: `path` and `name`.
    pub path: String,
    /// Several imports.
    pub list: String,
    /// Several imports below one `path`: `list`.
    pub group: String,
    /// An import with another name: `path` and `alias`.
    pub rename: String,
    /// A star import. Its child is the path.
    pub glob: String,
}

/// The words of a language whose modules form a tree. The code declares each module, also one
/// that has its own file, and a path walks the tree.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModuleTable {
    /// The word for the first module of the package.
    pub root: String,
    /// The word for the module that holds the code.
    pub current: String,
    /// The word for the module above.
    pub parent: String,
    /// The word for the type that holds the code.
    pub own_type: String,
    /// A file with one of these names has the files of its modules beside it. Any other file has
    /// them in a folder with its own name.
    pub beside: Vec<String>,
}

/// Where a manifest names the package of its folder and the packages that the code can use.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackages {
    name: Vec<String>,
    entry: String,
    default_entry: String,
    dependencies: Vec<String>,
    shared: String,
    folder: String,
    is_shared: String,
}

/// The keys of a package in a manifest.
#[derive(Debug)]
pub(crate) struct PackageSpec {
    /// The keys of the name of the package. The first one that has a value counts.
    pub name: Vec<KeyPath>,
    /// The key of the file with the first module, and the file that counts without the key.
    pub entry: KeyPath,
    pub default_entry: String,
    /// The tables of the packages that the code can use, by name.
    pub dependencies: Vec<KeyPath>,
    /// The table of a manifest in a folder above, for the packages that say so.
    pub shared: KeyPath,
    /// The key of a dependency that holds the folder of its package.
    pub folder: String,
    /// The key of a dependency that takes its folder from the shared table.
    pub is_shared: String,
}

impl TryFrom<RawPackages> for PackageSpec {
    type Error = TableError;

    fn try_from(raw: RawPackages) -> Result<Self, TableError> {
        Ok(Self {
            name: key_paths(raw.name)?,
            entry: KeyPath::parse(&raw.entry)?,
            default_entry: raw.default_entry,
            dependencies: key_paths(raw.dependencies)?,
            shared: KeyPath::parse(&raw.shared)?,
            folder: raw.folder,
            is_shared: raw.is_shared,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawPaths {
    separator: String,
    climb: String,
    templates: Vec<String>,
    package_file: Option<String>,
    version_mark: Option<String>,
    steps: Vec<Step>,
    #[serde(default)]
    external: Vec<String>,
    #[serde(default)]
    loaded: Vec<String>,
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
    packages: Option<RawPackages>,
    grammar: Option<String>,
    query: Option<String>,
    prefix: Option<String>,
    requirements: Option<RawRequirements>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequirements {
    list: String,
    name: String,
    version: String,
}

/// The list of the packages that a manifest requires from outside the project.
#[derive(Debug)]
pub(crate) struct RequirementSpec {
    pub list: KeyPath,
    /// The keys of one requirement that hold the start of its module paths and its version.
    pub name: String,
    pub version: String,
}

/// The grammar and the query that read a manifest that is not TOML.
pub(crate) struct ReaderNames<'a> {
    pub file: &'a str,
    pub grammar: &'a str,
    pub query: &'a str,
}

impl RawPaths {
    pub fn readers(&self) -> Result<Vec<ReaderNames<'_>>, TableError> {
        self.manifests
            .iter()
            .filter_map(|m| match (&m.grammar, &m.query) {
                (Some(grammar), Some(query)) => Some(Ok(ReaderNames {
                    file: &m.file,
                    grammar,
                    query,
                })),
                (None, None) => None,
                _ => Some(Err(bad(format!(
                    "{}: a manifest needs both a grammar and a query, or neither",
                    m.file
                )))),
            })
            .collect()
    }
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
    pub packages: Option<PackageSpec>,
    /// The key of the text that the module paths of this folder start with.
    pub prefix: Option<KeyPath>,
    pub requirements: Option<RequirementSpec>,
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
    /// A pack whose packages are folders has none.
    pub package_file: Option<String>,
    /// A segment of this mark and digits, or a suffix `.` of them, is a version and no name.
    pub version_mark: Option<String>,
    pub steps: Vec<Step>,
    /// Names that lie outside the project.
    pub external: HashSet<String>,
    /// The external names that the runtime has loaded before the code of the project runs. No file
    /// of the project takes their place.
    pub loaded: HashSet<String>,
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
        if raw.separator.is_empty() || raw.steps.is_empty() {
            return Err(bad("paths needs a separator and steps"));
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
                    packages: m.packages.map(PackageSpec::try_from).transpose()?,
                    prefix: m.prefix.as_deref().map(KeyPath::parse).transpose()?,
                    requirements: m
                        .requirements
                        .map(|r| {
                            Ok::<_, TableError>(RequirementSpec {
                                list: KeyPath::parse(&r.list)?,
                                name: r.name,
                                version: r.version,
                            })
                        })
                        .transpose()?,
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
            version_mark: raw.version_mark,
            steps: raw.steps,
            external: raw.external.into_iter().collect(),
            loaded: raw.loaded.into_iter().collect(),
            implicit_roots: raw.implicit_roots,
            manifests,
        })
    }
}
