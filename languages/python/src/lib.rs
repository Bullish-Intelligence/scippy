//! Python language pack.
//!
//! The pack supplies the grammar, the binding rules of the Stack Graphs Python crate,
//! a declaration query, and the Python module and symbol policy.
//!
//! # Project layout
//!
//! The pack reads ordinary projects with absolute and relative imports.
//! It finds the import root of each file as Python does for a script or a package:
//! the first directory, going up, that has no `__init__.py`.
//! A project without a manifest gets the package name `workspace`. Pass a name to change it.
//!
//! # Manifests
//!
//! The pack reads the `pyproject.toml` of the project root and of each shard, such as each code
//! root of a notes workspace. The module `manifest` lists what it reads.
//! - The manifest of the project root names the package of the symbols: the project name and
//!   the version.
//! - A package folder of a manifest, such as `src/pkg`, sets the import root of every file below
//!   it to the parent folder, `src`. A subfolder without `__init__.py` is then a namespace
//!   package, as in Python. The symbol of a file does not change, because it holds the import
//!   root and the module path together.
//! - A declared dependency whose name is the project name of another shard makes that shard a
//!   dependency. The core loads the package folders of the dependency into the binding engine of
//!   the dependent shard. Tests and scripts of the dependency stay out.
//!
//! A file outside every package folder keeps the rule of `__init__.py`. Without a manifest,
//! nothing changes. The pack does not read installed dependencies.
//!
//! # Symbols
//!
//! A symbol descriptor path starts with the project-relative path of the module,
//! then the classes that enclose the declaration, then the name.
//! The module path is the directory of the import root followed by the module path from that root.
//! Two import roots that hold a module of one name therefore get distinct symbols.
//!
//! | Declaration | Descriptor | Reach |
//! |---|---|---|
//! | module | `module/` | global |
//! | module-level function | `module/name().` | global |
//! | class | `module/Name#` | global |
//! | module-level variable | `module/name.` | global |
//! | method | `module/Class#name().` | global |
//! | class variable, `self.x` attribute | `module/Class#x.` | global |
//! | parameter of a function that no function holds | `module/f().(name)`, `module/Class#m().(name)` | global |
//! | local variable, anything else inside a function | none | document local |
//!
//! # Parameters
//!
//! A parameter of a module-level function or of a method has a global symbol with the parameter
//! descriptor, as in `scip-python`. A keyword argument names it from another document:
//! `f(name=1)` references `module/f().(name)`. `self` and `cls` are parameters like the others.
//! A parameter of a function that another function holds is local. No other document can call
//! that function. A lambda is an anonymous scope. Its parameters are local.
//!
//! A variable that rebinds a parameter of its own function, as in `size = max(size, 1)`, is that
//! parameter. It has the symbol of the parameter and a definition occurrence. This keeps the
//! later uses of the name on one symbol.
//!
//! # Assignment targets
//!
//! A reference at the span of a declaration names that declaration. The name in `self.x = v`
//! is a declaration of the field `x` of the class. It is a definition occurrence and no second
//! reference occurrence. The receiver can reach the field of a base class, and that does not make
//! the name ambiguous. The name in `other.x = v` declares nothing. It is a reference
//! that resolves through the receiver, to the field of the class of the value. It has no write
//! role. `scip-python` also marks a rebinding as a reference.
//!
//! A module is the file of a module, or the `__init__.py` of a package. Its symbol is the module
//! path, as a namespace. A package file at the project root has no module path and no symbol.
//! The binding rules define a module with an empty span at the start of the root node.
//! The query marks that node with `@module`. The definition occurrence of a module is the empty
//! range at line 0, column 0 of the document, as in `scip-python`. A name in an import statement
//! that names a module has the import role. Another reference to a module is a plain reference.
//!
//! Declarations that share one descriptor path in one document are one entity.
//! A variable that the code rebinds, and an overloaded function, each get one symbol.
//!
//! # Modules that share a name
//!
//! A package wins over a module of the same name, as in the Python import system.
//! When `a/__init__.py` and `a.py` both exist, no `import a` reaches `a.py`.
//! The pack names `a/__init__.py` as the file that shadows `a.py`.
//! The core skips `a.py` and raises the warning `shadowed-file`. The run does not fail.
//!
//! # Plain names and class scope
//!
//! A bare name in Python follows two scope rules that the binding rules do not enforce.
//! The model refuses the targets that break them. The reconciler drops those ends.
//!
//! - A bare name never names an instance attribute. Code reaches `self.x` with the receiver,
//!   so only a `@member` reference can end in a `self.x` field. In `__init__(self, id)`, the name
//!   `id` is the parameter, even when the engine also follows the value into the field `id`.
//! - A name that the class body binds is visible in that body only. A method, a nested function,
//!   and a nested class do not see it. A plain name in a method cannot name a class variable, a
//!   method, or a nested class of its own class. A plain name in the class body still can.
//!
//! A member reference, such as the `x` in `a.x`, never names a name that a function body binds:
//! a parameter, a local variable, or a nested function. The engine can still reach such a
//! name through value flow, for example the local `old` in `old = self.x`. The model refuses it.
//! A field passes, and so does a declaration inside a class that a function holds.
//!
//! # Builtins
//!
//! The binding rules ship a builtins stub, `builtins.py`. A reference that ends in the stub
//! resolves to an external symbol. The scheme follows `scip-python`, which names the standard
//! library package `python-stdlib`, with the module `builtins`:
//!
//! | Part | Value |
//! |---|---|
//! | scheme | `scippy`, as for every symbol of Scippy |
//! | manager | `python` |
//! | package name | `python-stdlib` |
//! | version | `typeshed-` and the first 12 characters of the typeshed commit that the stub header names |
//! | descriptors | `builtins/`, the classes that enclose the declaration, then the name |
//!
//! Examples: `builtins/len().`, `builtins/str#`, `builtins/str#join().`.
//! `scip-python` takes the version from the Python interpreter. Scippy runs no interpreter and
//! the stub comes from typeshed, so the stub header is the only version source that is true.
//! The version is empty when the header names no commit.
//! A local name of the stub has no symbol. Other code cannot address it. A parameter of a stub
//! function is global like any parameter, and the stub names few parameters.
//!
//! # Stub modules
//!
//! The grammar crate ships stubs of standard library modules, listed in `STUB_MODULES`. The pack
//! passes each one to the core as an external asset, next to the builtins. The asset name is the
//! file name that the crate gives, `<stubs>/typing.py`, and the `ROOT_PATH` global is the root
//! path of the stubs. The core declares the names of each stub as external symbols, with the
//! package of the builtins:
//!
//! | Declaration | Symbol |
//! |---|---|
//! | the module | `typing/` |
//! | a class, function, or variable of the stub | `typing/Any#`, `typing/final().`, `typing/Optional.` |
//! | a name that the stub binds to a builtin class, as in `List = list` | `builtins/list#` |
//!
//! The version comes from the typeshed commit in the header of the stub. `scip-python` gives
//! `builtins/list#` to `typing.List` too, because the type checker follows the alias. The pack
//! finds the aliases in the stub source: a top-level line `Name = name`, where the builtins
//! define `class name`.
//!
//! A reference to a typing name ends in the import binding and in the stub definition. This is
//! the shape of a project-internal import. The binding has no declaration. The stub definition
//! is an external declaration, so the reference resolves to its symbol. A project module that has
//! the name of a stub, such as `typing.py`, wins over the stub.

//! # Syntax that the grammar rejects
//!
//! The pack uses `tree-sitter-python` 0.23.5. Its grammar does not know three constructs of
//! Python 3.14. The pack repairs them in `Analysis::repair_syntax`. The core calls the repair for
//! a file that has a syntax error. The core parses the repaired text. It raises the warning
//! `repaired-syntax` and keeps the file. A file that still fails is skipped with `syntax-error`.
//! Every repair keeps the length in bytes and every line break, and it never changes the source
//! file. The module `repair` has the scanner.
//!
//! | Rule | Construct | Repair |
//! |---|---|---|
//! | R-1 | PEP 758: `except A, B, C:` and `except* A, B:` | The commas of the type list become `\|`. The references are the same as in the form with brackets. |
//! | R-2 | PEP 750: `t"..{x}.."` | The prefix `t` becomes `f`. The fields keep their references. |
//! | R-3 | PEP 696: `class C[T = int]` | The default becomes spaces. The names inside it get no occurrence. |
//!
//! R-3 loses facts, and the `repaired-syntax` message says so. The type parameter and its bound
//! stay. A skipped file would lose all of its facts, so the pack prefers the repair.
//!
//! The form `except A, B:` with two names needs no repair. The grammar reads it as the Python 2
//! form `except A, name:` and gives no error, so the core never calls the repair. The binding
//! rules of the fork have no rule for that form, so `B` is a reference and no binding. That is
//! the right result for Python 3.14. A test pins it. The repair still rewrites such a clause when
//! another construct in the same file triggers it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use scippy_core::{
    Analysis, BindingRules, DeclKind, Descriptor, ExternalIdentity, ExtractionSpec,
    HeaderSupertype, HierarchyFailure, Identity, InputLoss, InputProblem, LanguagePack, LossReason,
    Manifest, Package, ProjectModel, ProjectRelativePath, Reach, Redeclaration, ReferenceKind,
    Scope, Severity, Stage, SymbolKind,
};

mod manifest;
mod receiver;
mod repair;
mod rules;
mod scippy;

use manifest::Project;
use tree_sitter_stack_graphs_python::{STUB_MODULES, StubModule};

pub use scippy::PythonScippyPack;

pub struct PythonPack;

const QUERY: &str = include_str!("../queries/declarations.scm");

/// The name that the binding rules give to the builtins stub.
const BUILTINS_ASSET: &str = "<builtins>";

/// The package of the symbols of the builtins stub.
const STDLIB_MANAGER: &str = "python";
const STDLIB_PACKAGE: &str = "python-stdlib";
const BUILTINS_MODULE: &str = "builtins";

/// The typeshed commit that the header of the stub names, shortened to 12 characters.
/// The header has a line such as `# Derived from typeshed, ..., commit <40 hex digits>.`
fn stub_version(stub: &str) -> String {
    stub.lines()
        .take_while(|line| line.starts_with('#'))
        .filter_map(|line| line.split_once("commit "))
        .filter_map(|(_, rest)| {
            let hash: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
            (hash.len() == 40).then_some(hash)
        })
        .next()
        .map_or_else(String::new, |hash| format!("typeshed-{}", &hash[..12]))
}

impl LanguagePack for PythonPack {
    fn id(&self) -> &'static str {
        "python"
    }

    fn scip_language(&self) -> &'static str {
        "Python"
    }

    fn accepts(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "py")
    }

    fn analysis(&self) -> Option<&dyn Analysis> {
        Some(self)
    }
}

impl Analysis for PythonPack {
    fn graph_cache_key(&self) -> Option<String> {
        Some("python".to_owned())
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_python::LANGUAGE.into()
    }

    fn binding_rules(&self) -> BindingRules {
        let mut rules = rules::binding_rules();
        // The build script built the graphs of the builtins and the stubs from these rules.
        rules.prebuilt_assets = Some(include_bytes!(concat!(env!("OUT_DIR"), "/assets.bin")));
        rules
    }

    fn extraction_spec(&self) -> ExtractionSpec {
        ExtractionSpec { query: QUERY }
    }

    fn receiver_spans(&self, tree: &tree_sitter::Tree, source: &str) -> Vec<(u32, u32)> {
        receiver::receiver_spans(tree, source)
    }

    fn repair_syntax(&self, source: &str) -> Option<String> {
        repair::repair(source)
    }

    /// An inconsistent hierarchy raises an error in Python, so no order exists.
    fn hierarchy_failure(&self) -> HierarchyFailure {
        HierarchyFailure::Unordered
    }

    /// Each `class` statement makes its own class. A class in each branch of an `if` and an
    /// `else` never has the bases of both, and a base that names the class itself is the earlier
    /// class of the name. The index cannot tell which statement runs, so the first statement
    /// that names a base gives the bases.
    fn redeclaration(&self) -> Redeclaration {
        Redeclaration::First
    }

    /// `Generic[T].__mro_entries__` of CPython: `Generic[...]` leaves the base list when a later
    /// base has type arguments, or when the bare `Protocol` is a base. The base class that
    /// follows adds `Generic` to the order again, so the order stays valid.
    fn omitted_supertypes(&self, header: &[HeaderSupertype<'_>]) -> Vec<usize> {
        let bare_protocol = header
            .iter()
            .any(|b| !b.has_arguments && typing_name(b.symbol) == Some("Protocol"));
        header
            .iter()
            .enumerate()
            .filter(|(i, b)| {
                b.has_arguments
                    && typing_name(b.symbol) == Some("Generic")
                    && (bare_protocol || header[i + 1..].iter().any(|later| later.has_arguments))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn default_package(&self) -> Package {
        Package {
            manager: "python".into(),
            name: "workspace".into(),
            version: String::new(),
        }
    }

    fn manifest_name(&self) -> Option<&'static str> {
        Some("pyproject.toml")
    }

    fn project_model(
        &self,
        _root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        Box::new(PythonModel::new(files, manifests))
    }

    fn input_problems(
        &self,
        _root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Vec<InputProblem> {
        let paths: Vec<&str> = files.iter().map(ProjectRelativePath::as_str).collect();
        let manifest_path = |folder: &str| match folder {
            "" => "pyproject.toml".to_string(),
            folder => format!("{folder}/pyproject.toml"),
        };
        let mut out = Vec::new();
        let mut projects = Vec::new();
        for manifest in manifests {
            match Project::from_manifest(manifest, &paths) {
                Some(project) => projects.push(project),
                None => out.push(InputProblem::at(
                    Severity::Warning,
                    Stage::Discover,
                    LossReason::ManifestError,
                    &manifest_path(&manifest.folder),
                    "ignored: the manifest is not valid TOML".to_string(),
                )),
            }
        }
        // A dependency name that two roots share names no root, so the link is lost.
        for project in &projects {
            for name in &project.dependencies {
                let owners = project.owners(&projects, name);
                if owners.len() > 1 {
                    // The diagnostic names the manifest of the declaring root, so that a
                    // selection can tell whether it applies.
                    out.push(InputProblem::new(
                        Severity::Warning,
                        Stage::Discover,
                        LossReason::RootNameCollision,
                        // The links of the declaring root are lost. The project root has no
                        // path of its own: its loss lies in the run.
                        InputLoss::at_text(&project.folder, LossReason::RootNameCollision).scope,
                        Some(manifest_path(&project.folder)),
                        format!(
                            "the dependency {name} of {:?} names more than one root: {}. \
                             Add a dependency alias for it to the vault",
                            project.folder,
                            owners.join(", ")
                        ),
                    ));
                }
            }
        }
        out
    }
}

/// The name of a class that `typing` or `typing_extensions` defines, from its SCIP symbol:
/// `typing/Generic.` gives `Generic`. A symbol of another module gives `None`.
fn typing_name(symbol: &str) -> Option<&str> {
    let mut parts = symbol.split(' ');
    let descriptors = parts.nth(4)?;
    let (module, name) = descriptors.split_once('/')?;
    let name = name.strip_suffix('.')?;
    matches!(module, "typing" | "typing_extensions").then_some(name)
}

/// The set of package directories decides the import root of each file.
struct PythonModel {
    /// Directories that hold an `__init__.py`, as project-relative paths. The root is `""`.
    packages: BTreeSet<String>,
    /// The manifests of the project root and of the shards.
    projects: Vec<Project>,
    /// The version of the package that holds the builtins.
    stdlib_version: String,
    /// The stub modules of the standard library, by the file name of the asset.
    stubs: BTreeMap<String, Stub>,
    targets: Targets,
}

/// Who says which declarations a reference can name.
enum Targets {
    /// The rules of `accepts_target` filter the ends that the graph search found. The search does
    /// not know the scope rules of Python.
    Filtered,
    /// The engine read each name in the scope of its code, so each answer stands. A rule that
    /// filters it would only be a second reading of the scope: it refuses the default value of
    /// a method that names a class variable, which Python reads in the class scope.
    AsGiven,
}

/// A stub module as the project model sees it.
struct Stub {
    /// The path of the module, for example `["typing"]`.
    module: Vec<String>,
    version: String,
    /// The names that the stub binds to a builtin class: `List = list`. The key is the name
    /// and the value is the builtin class.
    aliases: BTreeMap<String, String>,
}

impl Stub {
    fn new(stub: &StubModule) -> Self {
        Self {
            module: stub.module.split('.').map(String::from).collect(),
            version: stub_version(stub.source),
            aliases: builtin_aliases(
                stub.source,
                tree_sitter_stack_graphs_python::STACK_GRAPHS_BUILTINS_SOURCE,
            ),
        }
    }
}

/// The names that a stub binds to a builtin class, as in `List = list` at the top level.
/// The stub names the class `list` and the builtins define `class list`.
fn builtin_aliases(stub: &str, builtins: &str) -> BTreeMap<String, String> {
    let is_name = |s: &str| {
        !s.is_empty()
            && !s.starts_with(|c: char| c.is_ascii_digit())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let classes: BTreeSet<&str> = builtins
        .lines()
        .filter_map(|line| line.strip_prefix("class "))
        .filter_map(|rest| rest.split(['(', ':']).next())
        .collect();
    stub.lines()
        .filter_map(|line| line.split_once(" = "))
        .filter(|(name, class)| is_name(name) && is_name(class) && classes.contains(class))
        .map(|(name, class)| (name.to_string(), class.to_string()))
        .collect()
}

impl PythonModel {
    fn new(files: &[ProjectRelativePath], manifests: &[Manifest]) -> Self {
        let paths: Vec<&str> = files.iter().map(ProjectRelativePath::as_str).collect();
        let projects = manifests
            .iter()
            .filter_map(|m| Project::from_manifest(m, &paths))
            .collect();
        let packages = files
            .iter()
            .filter_map(|f| {
                let path = f.as_str();
                match path.rsplit_once('/') {
                    Some((dir, "__init__.py")) => Some(dir.to_string()),
                    None if path == "__init__.py" => Some(String::new()),
                    _ => None,
                }
            })
            .collect();
        Self {
            packages,
            projects,
            stdlib_version: stub_version(
                tree_sitter_stack_graphs_python::STACK_GRAPHS_BUILTINS_SOURCE,
            ),
            stubs: STUB_MODULES
                .iter()
                .map(|stub| (stub.file_name(), Stub::new(stub)))
                .collect(),
            targets: Targets::Filtered,
        }
    }

    /// The model for the Scippy engine: it refuses no declaration of an answer.
    fn with_given_targets(self) -> Self {
        Self {
            targets: Targets::AsGiven,
            ..self
        }
    }

    /// The package of the standard library, at the given version.
    fn stdlib(version: &str) -> Package {
        Package {
            manager: STDLIB_MANAGER.to_string(),
            name: STDLIB_PACKAGE.to_string(),
            version: version.to_string(),
        }
    }

    /// The import root of a file: the directory above its topmost package directory,
    /// or the directory of the file when that directory is not a package.
    /// The result is a project-relative directory. The project root is `""`.
    fn import_root<'a>(&self, path: &'a str) -> &'a str {
        // A package folder of a manifest decides for the files below it.
        let declared = self
            .projects
            .iter()
            .filter_map(|p| p.package_of(path))
            .max_by_key(|p| p.len());
        if let Some(package) = declared {
            return &path[..package.rfind('/').unwrap_or(0)];
        }
        let mut dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        while self.packages.contains(dir) && !dir.is_empty() {
            dir = dir.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
        dir
    }

    /// The path components of the import root, and the module path below it.
    fn module_parts(&self, path: &str) -> (Vec<String>, Vec<String>) {
        let root = self.import_root(path);
        let below = if root.is_empty() {
            path
        } else {
            &path[root.len() + 1..]
        };
        let split = |s: &str| -> Vec<String> {
            s.split('/')
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect()
        };
        let mut module = split(below);
        if let Some(last) = module.last_mut() {
            if last == "__init__.py" {
                module.pop();
            } else if let Some(stem) = last.strip_suffix(".py") {
                *last = stem.to_string();
            }
        }
        (split(root), module)
    }

    fn module_descriptors(&self, path: &ProjectRelativePath) -> Vec<Descriptor> {
        let (root, module) = self.module_parts(path.as_str());
        root.into_iter()
            .chain(module)
            .map(Descriptor::Namespace)
            .collect()
    }
}

/// Escape a path as a regular expression that matches at the start of a string.
/// The binding rules read the `ROOT_PATH` global as a regular expression.
fn anchored_pattern(dir: &str) -> String {
    let mut out = String::from("^");
    for c in dir.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('/');
    out
}

impl ProjectModel for PythonModel {
    /// The project name and the version from the manifest of the project root.
    fn package(&self) -> Option<Package> {
        let project = self.projects.iter().find(|p| p.folder.is_empty())?;
        Some(Package {
            manager: "python".into(),
            name: project.raw_name.clone()?,
            version: project.version.clone().unwrap_or_default(),
        })
    }

    /// The shards whose project name the manifest of `shard` declares as a dependency.
    /// A name that two shards share names no shard.
    fn dependencies(&self, shard: &str) -> Vec<String> {
        let Some(own) = self.projects.iter().find(|p| p.folder == shard) else {
            return Vec::new();
        };
        own.dependencies
            .iter()
            .filter_map(|name| {
                let mut owners = own.owners(&self.projects, name).into_iter();
                match (owners.next(), owners.next()) {
                    (Some(owner), None) => Some(owner.to_string()),
                    _ => None,
                }
            })
            .collect()
    }

    /// A dependency provides the files of its package folders.
    fn provides(&self, path: &ProjectRelativePath) -> bool {
        self.projects
            .iter()
            .any(|p| p.package_of(path.as_str()).is_some())
    }

    fn resolver_globals(&self, path: &ProjectRelativePath) -> Vec<(String, String)> {
        let root = self.import_root(path.as_str());
        let value = if root.is_empty() {
            String::new()
        } else {
            anchored_pattern(root)
        };
        vec![("ROOT_PATH".to_string(), value)]
    }

    /// A package wins over a module of the same name, as in the Python import system.
    /// `a/__init__.py` shadows `a.py` in the same directory.
    fn shadowed_by(&self, path: &ProjectRelativePath) -> Option<ProjectRelativePath> {
        let (dir, name) = path
            .as_str()
            .rsplit_once('/')
            .unwrap_or(("", path.as_str()));
        let stem = name.strip_suffix(".py").filter(|s| *s != "__init__")?;
        let package = if dir.is_empty() {
            stem.to_string()
        } else {
            format!("{dir}/{stem}")
        };
        self.packages
            .contains(&package)
            .then(|| ProjectRelativePath::new(&format!("{package}/__init__.py")).ok())?
    }

    fn module_identity(&self, path: &ProjectRelativePath) -> Option<Identity> {
        let descriptors = self.module_descriptors(path);
        let Some(Descriptor::Namespace(name)) = descriptors.last() else {
            return None;
        };
        Some(Identity {
            reach: Reach::Global,
            display_name: name.clone(),
            descriptors,
            kind: SymbolKind::Module,
        })
    }

    fn identity(
        &self,
        path: &ProjectRelativePath,
        scopes: &[Scope],
        declaration: &Scope,
        siblings: &[Scope],
    ) -> Identity {
        describe(self.module_descriptors(path), scopes, declaration, siblings)
    }

    fn accepts_target(
        &self,
        reference: ReferenceKind,
        from: &[Scope],
        scopes: &[Scope],
        declaration: &Scope,
    ) -> bool {
        if matches!(self.targets, Targets::AsGiven) {
            return true;
        }
        if reference == ReferenceKind::Keyword {
            // The name in `f(name=v)` names a parameter. The default value of the parameter,
            // or any value that the callee holds, is no target. A class variable is a target:
            // the synthesized `__init__` of a dataclass takes the fields of the class.
            let in_class = scopes.last().is_some_and(|s| s.kind == DeclKind::Class);
            return declaration.kind == DeclKind::Parameter
                || (in_class && declaration.kind == DeclKind::Variable);
        }
        if reference == ReferenceKind::Member {
            // A name that a function body binds is not an attribute of any value.
            // Only value flow reaches it: `old = self.x` makes `old` a second end of `x`.
            // A field is the exception. A class that a function holds can have fields,
            // class variables, and methods, and they have an enclosing class.
            let in_function = scopes.last().is_some_and(|s| s.kind == DeclKind::Function);
            return declaration.kind == DeclKind::Field || !in_function;
        }
        // An instance attribute needs a receiver: `self.x`.
        if declaration.kind == DeclKind::Field {
            return false;
        }
        // A type parameter is visible in the whole definition that declares it, with its methods.
        if declaration.kind == DeclKind::TypeParameter {
            return true;
        }
        // A name in a class body is visible in that body only. A method, a nested function,
        // and a nested class do not see it.
        let owned_by_class = scopes.last().is_some_and(|s| s.kind == DeclKind::Class);
        !owned_by_class || from == scopes
    }

    fn external_identity(
        &self,
        asset: &str,
        scopes: &[Scope],
        declaration: &Scope,
    ) -> Option<ExternalIdentity> {
        if asset == BUILTINS_ASSET {
            // No code names the module of the builtins.
            if declaration.kind == DeclKind::Module {
                return None;
            }
            let module = vec![Descriptor::Namespace(BUILTINS_MODULE.to_string())];
            return self.external(&self.stdlib_version, module, scopes, declaration);
        }
        let stub = self.stubs.get(asset)?;
        // The module of a stub is the module that `import typing` names.
        if declaration.kind == DeclKind::Module {
            let module = stub.module.iter().cloned().map(Descriptor::Namespace);
            return Some(ExternalIdentity {
                package: Self::stdlib(&stub.version),
                descriptors: module.collect(),
                kind: SymbolKind::Module,
                display_name: declaration.name.clone(),
            });
        }
        // A stub that binds a name to a builtin class, such as `List = list`, names that class.
        // `scip-python` does the same, because the type checker follows the alias.
        if scopes.is_empty()
            && declaration.kind == DeclKind::Variable
            && let Some(class) = stub.aliases.get(&declaration.name)
        {
            let module = vec![Descriptor::Namespace(BUILTINS_MODULE.to_string())];
            let target = Scope {
                kind: DeclKind::Class,
                name: class.clone(),
            };
            return self.external(&self.stdlib_version, module, &[], &target);
        }
        let module = stub.module.iter().cloned().map(Descriptor::Namespace);
        self.external(&stub.version, module.collect(), scopes, declaration)
    }
}

impl PythonModel {
    /// The identity of a declaration of a module of the standard library.
    fn external(
        &self,
        version: &str,
        module: Vec<Descriptor>,
        scopes: &[Scope],
        declaration: &Scope,
    ) -> Option<ExternalIdentity> {
        let identity = describe(module, scopes, declaration, &[]);
        if identity.reach == Reach::Document {
            return None;
        }
        Some(ExternalIdentity {
            package: Self::stdlib(version),
            descriptors: identity.descriptors,
            kind: identity.kind,
            display_name: identity.display_name,
        })
    }
}

/// An anonymous scope has a name that starts with `@`, followed by a byte offset.
fn is_anonymous(scope: &Scope) -> bool {
    scope.name.starts_with('@')
}

/// The identity of a declaration below the given module descriptors.
fn describe(
    module_descriptors: Vec<Descriptor>,
    scopes: &[Scope],
    declaration: &Scope,
    siblings: &[Scope],
) -> Identity {
    let mut descriptors = module_descriptors;

    // A function that no other function holds can be called from another document.
    // Its parameters get global symbols, so that a keyword argument can name one.
    // A lambda is a function without a name. No other document can call it.
    let function_is_global = scopes
        .last()
        .is_some_and(|s| s.kind == DeclKind::Function && !is_anonymous(s))
        && !scopes[..scopes.len() - 1]
            .iter()
            .any(|s| s.kind == DeclKind::Function);
    // A variable that rebinds a parameter of its own function is that parameter.
    let rebinds_parameter = declaration.kind == DeclKind::Variable
        && scopes.last().is_some_and(|s| s.kind == DeclKind::Function)
        && siblings
            .iter()
            .any(|s| s.kind == DeclKind::Parameter && s.name == declaration.name);
    let parameter = Scope {
        kind: DeclKind::Parameter,
        name: declaration.name.clone(),
    };
    let declaration = if rebinds_parameter {
        &parameter
    } else {
        declaration
    };
    // A variable or a field that rebinds a class or a function of its own container is that
    // class or function. `Future = _asyncio.Future` after `class Future`, and `self.plain = v`
    // next to a property `plain`, name one entity. The entity keeps the kind of the class or of
    // the function. For a field, `siblings` lists the members of the class.
    let was_field = declaration.kind == DeclKind::Field;
    let member = if matches!(declaration.kind, DeclKind::Variable | DeclKind::Field) {
        siblings.iter().find(|s| {
            matches!(s.kind, DeclKind::Class | DeclKind::Function) && s.name == declaration.name
        })
    } else {
        None
    };
    let declaration = member.unwrap_or(declaration);

    // The part of the chain that names the owner of the declaration.
    // A `self.x` attribute belongs to the nearest enclosing class.
    let owners: &[Scope] = if was_field {
        let class = scopes.iter().rposition(|s| s.kind == DeclKind::Class);
        &scopes[..class.map_or(0, |i| i + 1)]
    } else {
        scopes
    };
    let inside_function = owners.iter().any(|s| s.kind == DeclKind::Function)
        || (was_field && !scopes.iter().any(|s| s.kind == DeclKind::Class));

    for owner in owners {
        descriptors.push(match owner.kind {
            DeclKind::Class => Descriptor::Type(owner.name.clone()),
            _ => Descriptor::Method {
                name: owner.name.clone(),
                disambiguator: String::new(),
            },
        });
    }
    let in_class = owners.last().is_some_and(|s| s.kind == DeclKind::Class);
    let (last, kind) = match declaration.kind {
        DeclKind::Function => (
            Descriptor::Method {
                name: declaration.name.clone(),
                disambiguator: String::new(),
            },
            if in_class {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            },
        ),
        DeclKind::Class => (
            Descriptor::Type(declaration.name.clone()),
            SymbolKind::Class,
        ),
        DeclKind::Variable => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Variable,
        ),
        DeclKind::Parameter if function_is_global => (
            Descriptor::Parameter(declaration.name.clone()),
            SymbolKind::Parameter,
        ),
        DeclKind::Parameter => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Parameter,
        ),
        DeclKind::Field => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Field,
        ),
        DeclKind::Module => (
            Descriptor::Namespace(declaration.name.clone()),
            SymbolKind::Module,
        ),
        DeclKind::TypeAlias => (
            Descriptor::Type(declaration.name.clone()),
            SymbolKind::TypeAlias,
        ),
        DeclKind::TypeParameter => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::TypeParameter,
        ),
        // The query of this pack never captures the other kinds.
        _ => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Variable,
        ),
    };
    descriptors.push(last);

    let local = if declaration.kind == DeclKind::Parameter {
        !function_is_global
    } else if declaration.kind == DeclKind::TypeParameter {
        // Only the document that declares a type parameter can address it.
        true
    } else {
        inside_function
    };
    Identity {
        reach: if local {
            Reach::Document
        } else {
            Reach::Global
        },
        descriptors,
        kind,
        display_name: declaration.name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<ProjectRelativePath> {
        list.iter()
            .map(|p| ProjectRelativePath::new(p).unwrap())
            .collect()
    }

    #[test]
    fn accepts_python_sources_only() {
        assert!(PythonPack.accepts(Path::new("src/app.py")));
        assert!(!PythonPack.accepts(Path::new("src/app.pyc")));
        assert!(!PythonPack.accepts(Path::new("app.ts")));
        assert!(!PythonPack.accepts(Path::new("py")));
    }

    #[test]
    fn the_import_root_is_the_directory_above_the_topmost_package() {
        let model = PythonModel::new(
            &paths(&[
                "app.py",
                "src/app.py",
                "src/services.py",
                "lib/pkg/__init__.py",
                "lib/pkg/mod.py",
                "lib/pkg/sub/__init__.py",
                "lib/pkg/sub/leaf.py",
                "__init__.py",
                "top/__init__.py",
            ]),
            &[],
        );
        assert_eq!(model.import_root("app.py"), "");
        assert_eq!(model.import_root("src/app.py"), "src");
        assert_eq!(model.import_root("lib/pkg/mod.py"), "lib");
        assert_eq!(model.import_root("lib/pkg/sub/leaf.py"), "lib");
        assert_eq!(model.import_root("lib/pkg/sub/__init__.py"), "lib");
        // A package at the project root has the project root as its import root.
        assert_eq!(model.import_root("top/__init__.py"), "");
    }

    #[test]
    fn module_paths_come_from_the_import_root() {
        let model = PythonModel::new(
            &paths(&["lib/pkg/__init__.py", "lib/pkg/sub/__init__.py"]),
            &[],
        );
        let parts = |p: &str| model.module_parts(p);
        assert_eq!(
            parts("lib/pkg/mod.py"),
            (vec!["lib".into()], vec!["pkg".into(), "mod".into()])
        );
        assert_eq!(
            parts("lib/pkg/sub/__init__.py"),
            (vec!["lib".into()], vec!["pkg".into(), "sub".into()])
        );
        assert_eq!(parts("x.py"), (vec![], vec!["x".into()]));
    }

    fn scope(kind: DeclKind, name: &str) -> Scope {
        Scope {
            kind,
            name: name.to_string(),
        }
    }

    #[test]
    fn a_plain_name_never_names_an_instance_attribute() {
        let model = PythonModel::new(&[], &[]);
        let class = [scope(DeclKind::Class, "C")];
        let init = [scope(DeclKind::Class, "C"), scope(DeclKind::Function, "f")];
        let field = scope(DeclKind::Field, "x");
        for from in [&class[..], &init[..]] {
            assert!(!model.accepts_target(ReferenceKind::Plain, from, &class, &field));
            assert!(model.accepts_target(ReferenceKind::Member, from, &class, &field));
        }
    }

    #[test]
    fn a_class_body_name_is_visible_in_the_class_body_only() {
        let model = PythonModel::new(&[], &[]);
        let class = vec![scope(DeclKind::Class, "C")];
        let method = vec![scope(DeclKind::Class, "C"), scope(DeclKind::Function, "m")];
        let inner = vec![scope(DeclKind::Class, "C"), scope(DeclKind::Class, "D")];
        let accepts = |kind, from: &[Scope], scopes: &[Scope], name: &str| {
            model.accepts_target(kind, from, scopes, &scope(kind_of(name), name))
        };
        fn kind_of(name: &str) -> DeclKind {
            if name == "m" {
                DeclKind::Function
            } else {
                DeclKind::Variable
            }
        }
        let plain = ReferenceKind::Plain;
        // The class body reaches its own variable.
        assert!(accepts(plain, &class, &class, "count"));
        // A method and a nested class do not.
        assert!(!accepts(plain, &method, &class, "count"));
        assert!(!accepts(plain, &inner, &class, "count"));
        assert!(!accepts(plain, &method, &class, "m"));
        // A member reference always passes. A local of a method passes in the method.
        assert!(accepts(ReferenceKind::Member, &method, &class, "count"));
        assert!(accepts(plain, &method, &method, "local"));
        // A module-level name passes everywhere.
        assert!(accepts(plain, &method, &[], "top"));
    }

    #[test]
    fn a_member_reference_never_names_a_name_that_a_function_binds() {
        let model = PythonModel::new(&[], &[]);
        let method = vec![scope(DeclKind::Class, "C"), scope(DeclKind::Function, "m")];
        let local_class = vec![scope(DeclKind::Function, "f"), scope(DeclKind::Class, "L")];
        let function = vec![scope(DeclKind::Function, "f")];
        let member = ReferenceKind::Member;
        let accepts = |scopes: &[Scope], kind| {
            model.accepts_target(member, &method, scopes, &scope(kind, "x"))
        };
        // A local variable, a parameter, and a nested function are not attributes.
        assert!(!accepts(&method, DeclKind::Variable));
        assert!(!accepts(&method, DeclKind::Parameter));
        assert!(!accepts(&function, DeclKind::Function));
        // A field is an attribute, even when the function has no class.
        assert!(accepts(&method, DeclKind::Field));
        assert!(accepts(&function, DeclKind::Field));
        // A class that a function holds keeps its class variables and methods.
        assert!(accepts(&local_class, DeclKind::Variable));
        assert!(accepts(&local_class, DeclKind::Function));
        // A module variable and a class variable are attributes.
        assert!(accepts(&[], DeclKind::Variable));
        assert!(accepts(&[scope(DeclKind::Class, "C")], DeclKind::Variable));
        // A plain reference keeps its own rules.
        assert!(model.accepts_target(
            ReferenceKind::Plain,
            &method,
            &method,
            &scope(DeclKind::Variable, "x")
        ));
    }

    #[test]
    fn a_keyword_argument_names_a_parameter_only() {
        let model = PythonModel::new(&[], &[]);
        let method = vec![scope(DeclKind::Class, "C"), scope(DeclKind::Function, "m")];
        let keyword = ReferenceKind::Keyword;
        let accepts = |kind| model.accepts_target(keyword, &[], &method, &scope(kind, "x"));
        assert!(accepts(DeclKind::Parameter));
        // The default value of a parameter, a field, and a method are no targets.
        assert!(!accepts(DeclKind::Variable));
        assert!(!accepts(DeclKind::Field));
        assert!(!accepts(DeclKind::Function));
        assert!(!accepts(DeclKind::Class));
        // A class variable is a field of a synthesized `__init__`.
        let class = vec![scope(DeclKind::Class, "C")];
        assert!(model.accepts_target(keyword, &[], &class, &scope(DeclKind::Variable, "x")));
        assert!(!model.accepts_target(keyword, &[], &class, &scope(DeclKind::Function, "m")));
    }

    #[test]
    fn a_package_shadows_a_module_of_the_same_name() {
        let model = PythonModel::new(
            &paths(&[
                "a.py",
                "a/__init__.py",
                "src/util.py",
                "src/util/__init__.py",
                "src/util/extra.py",
                "solo.py",
                "pkg/__init__.py",
                "pkg/mod.py",
                "pkg/sub.py",
                "pkg/sub/leaf.py",
            ]),
            &[],
        );
        let shadowed = |p: &str| {
            model
                .shadowed_by(&ProjectRelativePath::new(p).unwrap())
                .map(|w| w.as_str().to_string())
        };
        assert_eq!(shadowed("a.py").as_deref(), Some("a/__init__.py"));
        assert_eq!(
            shadowed("src/util.py").as_deref(),
            Some("src/util/__init__.py")
        );
        // Another module of the package stays. So does a module with no package of its name.
        assert_eq!(shadowed("src/util/extra.py"), None);
        assert_eq!(shadowed("solo.py"), None);
        assert_eq!(shadowed("pkg/mod.py"), None);
        // A directory without `__init__.py` is not a package. It does not shadow a module.
        assert_eq!(shadowed("pkg/sub.py"), None);
        // A package file never shadows itself.
        assert_eq!(shadowed("a/__init__.py"), None);
    }

    #[test]
    fn a_module_gets_a_namespace_symbol_from_its_import_root() {
        let model = PythonModel::new(
            &paths(&["lib/pkg/__init__.py", "lib/pkg/mod.py", "__init__.py"]),
            &[],
        );
        let identity = |p: &str| model.module_identity(&ProjectRelativePath::new(p).unwrap());
        let names = |p: &str| -> Option<(Vec<String>, String)> {
            identity(p).map(|i| {
                assert_eq!(i.reach, Reach::Global);
                assert_eq!(i.kind, SymbolKind::Module);
                let names = i
                    .descriptors
                    .iter()
                    .map(|d| match d {
                        Descriptor::Namespace(n) => n.clone(),
                        other => panic!("{other:?}"),
                    })
                    .collect();
                (names, i.display_name)
            })
        };
        assert_eq!(
            names("lib/pkg/mod.py"),
            Some((vec!["lib".into(), "pkg".into(), "mod".into()], "mod".into()))
        );
        // A package file names the package.
        assert_eq!(
            names("lib/pkg/__init__.py"),
            Some((vec!["lib".into(), "pkg".into()], "pkg".into()))
        );
        assert_eq!(names("x.py"), Some((vec!["x".into()], "x".into())));
        // A package file at the project root has no module name.
        assert!(identity("__init__.py").is_none());
    }

    fn names(identity: &Identity) -> Vec<String> {
        identity
            .descriptors
            .iter()
            .map(|d| match d {
                Descriptor::Namespace(n) => format!("{n}/"),
                Descriptor::Type(n) => format!("{n}#"),
                Descriptor::Term(n) => format!("{n}."),
                Descriptor::Method { name, .. } => format!("{name}()."),
                Descriptor::Parameter(n) => format!("({n})"),
            })
            .collect()
    }

    #[test]
    fn a_parameter_of_a_global_function_is_global() {
        let model = PythonModel::new(&[], &[]);
        let path = ProjectRelativePath::new("m.py").unwrap();
        let param = scope(DeclKind::Parameter, "x");
        let id = |scopes: &[Scope], decl: &Scope, siblings: &[Scope]| {
            model.identity(&path, scopes, decl, siblings)
        };
        let function = [scope(DeclKind::Function, "f")];
        let found = id(&function, &param, &[]);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Parameter);
        assert_eq!(names(&found), ["m/", "f().", "(x)"]);
        // A method gives its class to the path. `self` is a parameter like any other.
        let method = [scope(DeclKind::Class, "C"), scope(DeclKind::Function, "m")];
        let found = id(&method, &scope(DeclKind::Parameter, "self"), &[]);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(names(&found), ["m/", "C#", "m().", "(self)"]);
        // A function that another function holds is out of reach. So are its parameters.
        let inner = [
            scope(DeclKind::Function, "f"),
            scope(DeclKind::Function, "g"),
        ];
        assert_eq!(id(&inner, &param, &[]).reach, Reach::Document);
        // A lambda in a class body has no function. Its parameter stays local.
        let class = [scope(DeclKind::Class, "C")];
        assert_eq!(id(&class, &param, &[]).reach, Reach::Document);
        assert_eq!(id(&[], &param, &[]).reach, Reach::Document);
    }

    #[test]
    fn a_variable_that_rebinds_a_parameter_is_the_parameter() {
        let model = PythonModel::new(&[], &[]);
        let path = ProjectRelativePath::new("m.py").unwrap();
        let function = [scope(DeclKind::Function, "f")];
        let variable = scope(DeclKind::Variable, "x");
        let siblings = [scope(DeclKind::Parameter, "x")];
        let found = model.identity(&path, &function, &variable, &siblings);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Parameter);
        assert_eq!(names(&found), ["m/", "f().", "(x)"]);
        // Another name stays a local variable.
        let other = scope(DeclKind::Variable, "y");
        assert_eq!(
            model.identity(&path, &function, &other, &siblings).reach,
            Reach::Document
        );
        // A class body variable never takes the parameter of a lambda.
        let class = [scope(DeclKind::Class, "C")];
        let found = model.identity(&path, &class, &variable, &siblings);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(names(&found), ["m/", "C#", "x."]);
    }

    #[test]
    fn a_variable_or_a_field_that_rebinds_a_member_is_the_member() {
        let model = PythonModel::new(&[], &[]);
        let path = ProjectRelativePath::new("m.py").unwrap();
        let id = |scopes: &[Scope], decl: &Scope, siblings: &[Scope]| {
            model.identity(&path, scopes, decl, siblings)
        };
        // A module variable that rebinds a class is the class, with the kind of the class.
        let variable = scope(DeclKind::Variable, "Future");
        let class_sibling = [scope(DeclKind::Class, "Future")];
        let found = id(&[], &variable, &class_sibling);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Class);
        assert_eq!(names(&found), ["m/", "Future#"]);
        // A module variable that rebinds a function is the function.
        let function_sibling = [scope(DeclKind::Function, "Future")];
        let found = id(&[], &variable, &function_sibling);
        assert_eq!(found.kind, SymbolKind::Function);
        assert_eq!(names(&found), ["m/", "Future()."]);
        // In a class body, the function is a method.
        let class = [scope(DeclKind::Class, "C")];
        let found = id(&class, &variable, &function_sibling);
        assert_eq!(found.kind, SymbolKind::Method);
        assert_eq!(names(&found), ["m/", "C#", "Future()."]);
        // A field next to a property of its class is the method.
        let field = scope(DeclKind::Field, "Future");
        let method = [scope(DeclKind::Class, "C"), scope(DeclKind::Function, "m")];
        let found = id(&method, &field, &function_sibling);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Method);
        assert_eq!(names(&found), ["m/", "C#", "Future()."]);
        // A name that no member has stays a variable or a field.
        let other = [
            scope(DeclKind::Class, "Other"),
            scope(DeclKind::Variable, "Future"),
        ];
        let found = id(&[], &variable, &other[1..]);
        assert_eq!(found.kind, SymbolKind::Variable);
        let found = id(&method, &field, &other);
        assert_eq!(found.kind, SymbolKind::Field);
        assert_eq!(names(&found), ["m/", "C#", "Future."]);
        // A member of another kind does not merge: a variable next to a variable.
        let found = id(&[], &variable, &[scope(DeclKind::Variable, "Future")]);
        assert_eq!(found.kind, SymbolKind::Variable);
        // In a function, the merge stays local to the document.
        let function = [scope(DeclKind::Function, "f")];
        let found = id(&function, &variable, &class_sibling);
        assert_eq!(found.reach, Reach::Document);
    }

    #[test]
    fn a_stub_alias_is_the_builtin_class() {
        let stub = "class Any:\n    pass\nList = list\nText = str\nOther = missing\nx = 1\n    Deep = int\n";
        let builtins = "class list(object):\n    pass\nclass str:\n    pass\n";
        let aliases = builtin_aliases(stub, builtins);
        assert_eq!(aliases.get("List").map(String::as_str), Some("list"));
        assert_eq!(aliases.get("Text").map(String::as_str), Some("str"));
        // A name of no builtin class, a plain value, and an indented line are no alias.
        assert_eq!(aliases.len(), 2);
    }

    #[test]
    fn a_stub_declaration_gets_an_external_symbol_in_the_standard_library() {
        let model = PythonModel::new(&[], &[]);
        let asset = STUB_MODULES[0].file_name();
        let external =
            |scopes: &[Scope], decl: &Scope| model.external_identity(&asset, scopes, decl);
        let any = external(&[], &scope(DeclKind::Class, "Any")).unwrap();
        assert_eq!(names_of(&any), ["typing/", "Any#"]);
        assert_eq!(any.package.name, "python-stdlib");
        assert!(any.package.version.starts_with("typeshed-"));
        // An alias of a builtin class is that class.
        let list = external(&[], &scope(DeclKind::Variable, "List")).unwrap();
        assert_eq!(names_of(&list), ["builtins/", "list#"]);
        assert_eq!(list.kind, SymbolKind::Class);
        // The same name inside a class is no alias.
        let inner = external(
            &[scope(DeclKind::Class, "IO")],
            &scope(DeclKind::Variable, "List"),
        )
        .unwrap();
        assert_eq!(names_of(&inner), ["typing/", "IO#", "List."]);
        // The module has a symbol. The builtins module has none.
        let module = external(&[], &scope(DeclKind::Module, "typing")).unwrap();
        assert_eq!(names_of(&module), ["typing/"]);
        assert_eq!(module.kind, SymbolKind::Module);
        assert!(
            model
                .external_identity(BUILTINS_ASSET, &[], &scope(DeclKind::Module, "x"))
                .is_none()
        );
        // An unknown asset gives nothing.
        assert!(
            model
                .external_identity("<other>", &[], &scope(DeclKind::Class, "Any"))
                .is_none()
        );
        // A local name inside a stub function gives nothing.
        assert!(
            external(
                &[scope(DeclKind::Function, "f")],
                &scope(DeclKind::Variable, "x")
            )
            .is_none()
        );
    }

    fn names_of(identity: &ExternalIdentity) -> Vec<String> {
        identity
            .descriptors
            .iter()
            .map(|d| match d {
                Descriptor::Namespace(n) => format!("{n}/"),
                Descriptor::Type(n) => format!("{n}#"),
                Descriptor::Term(n) => format!("{n}."),
                Descriptor::Method { name, .. } => format!("{name}()."),
                Descriptor::Parameter(n) => format!("({n})"),
            })
            .collect()
    }

    #[test]
    fn the_root_path_global_is_an_anchored_pattern() {
        let model = PythonModel::new(&paths(&["a.b/c.py"]), &[]);
        let globals = model.resolver_globals(&ProjectRelativePath::new("a.b/c.py").unwrap());
        assert_eq!(globals, [("ROOT_PATH".to_string(), "^a\\.b/".to_string())]);
        let top = model.resolver_globals(&ProjectRelativePath::new("x.py").unwrap());
        assert_eq!(top, [("ROOT_PATH".to_string(), String::new())]);
    }
}
