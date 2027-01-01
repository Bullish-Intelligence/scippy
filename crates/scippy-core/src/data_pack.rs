//! The language pack that is data: a table and query files, with no code of its own.
//!
//! The engine reads the files and resolves the references. This module names the symbols: the
//! rules here hold for every language, and the `[symbols]` table of the pack holds the rest.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use scippy_engine::{
    Claim, Listing, Mirror, ModuleNames, Native, Outside, Pack, Prefixes, ProjectName,
};
use scippy_model::{
    DeclKind, Descriptor, InputProblem, LossReason, Package, ProjectRelativePath, Scope, Severity,
    Stage, SymbolKind, unfit_field,
};

use crate::engine::analyze_with_engine;
use crate::error::PrepareError;
use crate::language::{
    Identity, LanguagePack, Manifest, OutsideIdentity, PackDocument, PackInput, PackOutput,
    PreparedPack, ProjectModel, Reach,
};
use crate::project::ProjectFile;

/// A language pack made of data only.
#[derive(Clone)]
pub struct DataPack(Arc<Pack>);

impl DataPack {
    pub fn new(pack: Pack) -> Self {
        Self(Arc::new(pack))
    }
}

impl LanguagePack for DataPack {
    fn id(&self) -> &str {
        self.0.id()
    }

    fn scip_language(&self) -> &str {
        self.0.name()
    }

    fn accepts(&self, path: &Path) -> bool {
        // A name that is not UTF-8 is a loss that the walker reports, so the pack must take it.
        self.0.claims_name(&path.to_string_lossy()) == Some(Claim::Source)
    }

    /// A data pack has no settings.
    fn prepare(&self, settings: &toml::Table) -> Result<Box<dyn PreparedPack>, PrepareError> {
        if let Some(key) = settings.keys().next() {
            let id = self.id();
            return Err(PrepareError {
                pack: id.to_owned(),
                message: format!("scippy.toml: [{id}] takes no settings, and has the key `{key}`"),
            });
        }
        Ok(Box::new(self.clone()))
    }
}

impl PreparedPack for DataPack {
    fn hides(&self, path: &str) -> bool {
        self.0.skips(path.rsplit('/').next().unwrap_or(path))
    }

    fn root_manifest(&self) -> Option<&str> {
        self.0.symbols().manifest()
    }

    /// Every manifest that the engine claims: its search roots and packages come from all of them.
    fn manifest_files(&self, files: &[ProjectFile]) -> Vec<ProjectRelativePath> {
        files
            .iter()
            .filter(|f| self.0.claims(&f.path) == Some(Claim::Manifest))
            .map(|f| f.path.clone())
            .collect()
    }

    fn project_model(
        &self,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
        lose: &mut dyn FnMut(InputProblem),
    ) -> Box<dyn ProjectModel> {
        // The engine reports the loss of the other manifests that do not parse.
        let mut name = ProjectName::default();
        let mut documents = Vec::new();
        for m in manifests {
            let root = Some(m.path.as_str()) == self.root_manifest();
            match self.0.manifest(&m.path, &m.text) {
                Some(doc) => {
                    if root {
                        name = self.0.symbols().project_name(&doc);
                        leave_unfit(&mut name, &m.path, lose);
                    }
                    documents.push((&m.path, doc));
                }
                None if root => lose(InputProblem::at(
                    Severity::Warning,
                    Stage::Discover,
                    LossReason::ManifestError,
                    m.path.as_str(),
                    "the manifest does not parse. The project gets no name and no version from it"
                        .to_owned(),
                )),
                None => {}
            }
        }
        let prefixes = self
            .0
            .prefixes(documents.iter().map(|(path, doc)| (*path, doc)));
        let twins = if self.0.symbols().module == ModuleNames::Folder {
            twins(&self.0, files, &prefixes)
        } else {
            HashSet::new()
        };
        Box::new(DataModel {
            pack: Arc::clone(&self.0),
            twins,
            name,
            modules: files
                .iter()
                .map(|f| self.0.module_names(f, &prefixes).join("/"))
                .collect(),
            prefixes,
            files: files.iter().cloned().collect(),
        })
    }

    fn analyze(&self, input: &PackInput) -> PackOutput {
        analyze_with_engine(&self.0, input)
    }

    fn builds_natives(&self) -> bool {
        self.0.builds_natives()
    }

    fn mirrors(&self, natives: &[Native], files: &[ProjectRelativePath]) -> Vec<Mirror> {
        self.0.mirrors(natives, files)
    }
}

/// Take out of the name of the project what no symbol can hold, and report it.
fn leave_unfit(
    name: &mut ProjectName,
    manifest: &ProjectRelativePath,
    lose: &mut dyn FnMut(InputProblem),
) {
    for (what, field) in [("name", &mut name.name), ("version", &mut name.version)] {
        if let Some(reason) = field.as_deref().and_then(unfit_field) {
            lose(InputProblem::at(
                Severity::Warning,
                Stage::Discover,
                LossReason::ManifestError,
                manifest.as_str(),
                format!("the project gets no {what} from the manifest: {reason}"),
            ));
            *field = None;
        }
    }
}

/// The view of one project.
struct DataModel {
    pack: Arc<Pack>,
    name: ProjectName,
    files: HashSet<ProjectRelativePath>,
    /// The path of the module of each file.
    modules: HashSet<String>,
    prefixes: Prefixes,
    /// The folders whose module path another folder has.
    twins: HashSet<String>,
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The folders whose module path another folder has too, such as copies of one module.
fn twins(pack: &Pack, files: &[ProjectRelativePath], prefixes: &Prefixes) -> HashSet<String> {
    let folders: HashMap<&str, &ProjectRelativePath> = files
        .iter()
        .map(|file| (folder_of(file.as_str()), file))
        .collect();
    let mut paths: HashMap<Vec<String>, Vec<&str>> = HashMap::new();
    for (folder, file) in folders {
        let path = pack.module_names(file, prefixes);
        paths.entry(path).or_default().push(folder);
    }
    let shared = paths.into_values().filter(|folders| folders.len() > 1);
    shared.flatten().map(str::to_owned).collect()
}

impl DataModel {
    /// The namespaces of the module of a document: its module path, then `./<folder>` for a folder
    /// whose path another folder has (`./.` for the root), and one for a unit that is not the main
    /// one of its folder. So the symbols of two units are never equal. Every folder of a shared
    /// path has the second namespace, so a symbol never passes from one folder to another.
    fn names(&self, document: &PackDocument) -> Vec<String> {
        let mut names = self.pack.module_names(&document.path, &self.prefixes);
        let folder = folder_of(document.path.as_str());
        if let Some(folder) = self.twins.get(folder) {
            let folder = if folder.is_empty() { "." } else { folder };
            names.push(format!("./{folder}"));
        }
        if let Some(apart) = document.unit.as_ref().and_then(|u| u.apart.clone()) {
            // Without a module path, a folder could have the name of the unit.
            if names.is_empty() {
                names.push(".".to_owned());
            }
            names.push(apart);
        }
        names
    }
}

impl ProjectModel for DataModel {
    fn package(&self) -> Package {
        let version = self.name.name.as_ref().and(self.name.version.clone());
        Package {
            manager: self.pack.symbols().manager.clone(),
            name: self.name.name.clone().unwrap_or("workspace".to_owned()),
            version: version.unwrap_or_default(),
        }
    }

    fn shadowed_by(&self, path: &ProjectRelativePath) -> Option<ProjectRelativePath> {
        self.pack.hidden_by(path).filter(|p| self.files.contains(p))
    }

    fn module_identity(&self, document: &PackDocument) -> Option<Identity> {
        let names = self.names(document);
        let written = document.unit.as_ref().and_then(|u| u.name.as_ref());
        let last = names.last()?;
        Some(Identity {
            reach: Reach::Global,
            display_name: written.map_or(last, |(_, name)| name).clone(),
            descriptors: namespaces(names.iter().map(String::as_str)),
            kind: SymbolKind::Module,
        })
    }

    fn identity(
        &self,
        document: &PackDocument,
        scopes: &[Scope],
        declaration: &Scope,
        siblings: &[Scope],
    ) -> Identity {
        // An attribute that a method sets belongs to the nearest type.
        let of_type = declaration.kind == DeclKind::Field;
        let owners = match scopes.iter().rposition(|s| is_type(s.kind)) {
            Some(at) if of_type => &scopes[..=at],
            None if of_type => &[],
            _ => scopes,
        };
        let declaration = &rebound(declaration, scopes, siblings);

        let names = self.names(document);
        let mut module = names.join("/");
        let mut descriptors = namespaces(names.iter().map(String::as_str));
        for scope in owners.iter().chain([declaration]) {
            let mut one = descriptor(scope);
            if scope.kind == DeclKind::Namespace {
                module = format!("{module}/{}", scope.name);
                // A module in this file and a module with a file of its own can have one path,
                // when a build uses only one of them. They are two symbols.
                if self.modules.contains(&module) {
                    one = Descriptor::Type(scope.name.clone());
                }
            }
            descriptors.push(one);
        }

        let is_function = |s: &Scope| s.kind == DeclKind::Function;
        let global = match declaration.kind {
            DeclKind::Parameter => {
                self.pack.symbols().global_parameters
                    && scopes.split_last().is_some_and(|(function, around)| {
                        is_function(function)
                            && !is_anonymous(function)
                            && !around.iter().any(is_function)
                    })
            }
            // Only the file that declares a type parameter can name it.
            DeclKind::TypeParameter => false,
            _ => !owners.iter().any(is_function) && !(of_type && owners.is_empty()),
        };
        Identity {
            reach: if global {
                Reach::Global
            } else {
                Reach::Document
            },
            descriptors,
            kind: symbol_kind(declaration.kind, owners.last()),
            display_name: declaration.name.clone(),
        }
    }

    fn reads_siblings(&self) -> bool {
        self.pack.symbols().rebinding
    }
}

/// The declaration that `declaration` binds again, or itself. The siblings are the other
/// declarations of its name in its container. The list is empty for a language where each is an
/// entity.
fn rebound(declaration: &Scope, scopes: &[Scope], siblings: &[Scope]) -> Scope {
    let in_function = scopes.last().is_some_and(|s| s.kind == DeclKind::Function);
    let first = |kinds: &[DeclKind]| siblings.iter().find(|s| kinds.contains(&s.kind));
    let member = [DeclKind::Class, DeclKind::Function];
    let earlier = match declaration.kind {
        DeclKind::Variable if in_function => {
            first(&[DeclKind::Parameter]).or_else(|| first(&member))
        }
        DeclKind::Variable | DeclKind::Field => first(&member),
        _ => None,
    };
    earlier.unwrap_or(declaration).clone()
}

/// The engine names a scope without a name by its place: `@` and a byte offset.
fn is_anonymous(scope: &Scope) -> bool {
    scope.name.starts_with('@')
}

fn is_type(kind: DeclKind) -> bool {
    matches!(
        kind,
        DeclKind::Class | DeclKind::Enum | DeclKind::Interface | DeclKind::TypeAlias
    )
}

fn namespaces<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<Descriptor> {
    let names = names.into_iter();
    names.map(|n| Descriptor::Namespace(n.to_owned())).collect()
}

fn descriptor(declaration: &Scope) -> Descriptor {
    let name = declaration.name.clone();
    match declaration.kind {
        DeclKind::Function => Descriptor::Method {
            name,
            disambiguator: String::new(),
        },
        DeclKind::Module | DeclKind::Namespace => Descriptor::Namespace(name),
        DeclKind::Parameter | DeclKind::TypeParameter => Descriptor::Parameter(name),
        kind if is_type(kind) => Descriptor::Type(name),
        _ => Descriptor::Term(name),
    }
}

fn symbol_kind(kind: DeclKind, owner: Option<&Scope>) -> SymbolKind {
    match kind {
        DeclKind::Function if owner.is_some_and(|o| is_type(o.kind)) => SymbolKind::Method,
        DeclKind::Function => SymbolKind::Function,
        DeclKind::Class => SymbolKind::Class,
        DeclKind::Enum => SymbolKind::Enum,
        DeclKind::Interface => SymbolKind::Interface,
        DeclKind::TypeAlias => SymbolKind::TypeAlias,
        DeclKind::TypeParameter => SymbolKind::TypeParameter,
        DeclKind::Field => SymbolKind::Field,
        DeclKind::Namespace => SymbolKind::Namespace,
        DeclKind::Parameter => SymbolKind::Parameter,
        DeclKind::Module => SymbolKind::Module,
        _ => SymbolKind::Variable,
    }
}

/// The package that is no part of the project: the library of the language, or another one.
fn outside_package(pack: &Pack, other: Option<&str>) -> Package {
    let symbols = pack.symbols();
    let library = symbols.library.as_ref().filter(|_| other.is_none());
    let name = other.or(library.map(|l| l.name.as_str()));
    Package {
        manager: symbols.manager.clone(),
        name: name.unwrap_or_default().to_owned(),
        version: library.map_or_else(String::new, |l| l.version.clone()),
    }
}

/// The identity of a name that the pack lists as built in, or of a member of the built-in class
/// `class`.
pub(crate) fn builtin_identity(
    pack: &Pack,
    class: Option<&str>,
    name: &str,
    kind: DeclKind,
) -> OutsideIdentity {
    let library = pack.symbols().library.as_ref();
    let mut descriptors = namespaces(library.map(|l| l.builtins.as_str()));
    let class = class.map(|class| Scope {
        kind: DeclKind::Class,
        name: class.to_owned(),
    });
    let declaration = Scope {
        kind,
        name: name.to_owned(),
    };
    descriptors.extend(class.iter().chain([&declaration]).map(descriptor));
    OutsideIdentity {
        package: outside_package(pack, None),
        descriptors,
        kind: symbol_kind(kind, class.as_ref()),
        display_name: declaration.name,
    }
}

/// The identity of a module outside the project, or of a name in it. A module that the pack lists
/// is in the library of the language, if the pack names one. Any other module is in the package
/// with its first name.
///
/// The engine does not know what the name is, and a library can write an alias such as
/// `List = list` as a name of its own, so the symbol of a name is not the symbol of what it stands
/// for.
pub(crate) fn outside_identity(pack: &Pack, outside: &Outside) -> OutsideIdentity {
    let path = outside.path();
    let of_library = outside.listing() == Listing::Listed && pack.symbols().library.is_some();
    let first = path.first().filter(|_| !of_library);
    // A module that is one folder has one namespace: its whole path.
    let whole = path.join(pack.separator());
    let mut descriptors = match pack.symbols().module {
        ModuleNames::Folder => namespaces([whole.as_str()]),
        ModuleNames::File | ModuleNames::Package => namespaces(path.iter().map(String::as_str)),
    };
    let (kind, display_name) = match outside.name() {
        Some(name) => {
            descriptors.push(Descriptor::Term(name.to_owned()));
            (SymbolKind::Unspecified, name)
        }
        None => (SymbolKind::Module, path.last().map_or("", String::as_str)),
    };
    let package = match outside.package() {
        Some((name, version)) => Package {
            manager: pack.symbols().manager.clone(),
            name: name.to_owned(),
            version: version.to_owned(),
        },
        None => outside_package(pack, first.map(String::as_str)),
    };
    OutsideIdentity {
        package,
        descriptors,
        kind,
        display_name: display_name.to_owned(),
    }
}
