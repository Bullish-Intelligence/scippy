//! The `[symbols]` table of a pack: what the symbols of its language are made of.
//!
//! The rules that hold for every language are in the core: a type is a type descriptor, a function
//! inside a type is a method, and a name inside a function is local to its file. This table holds
//! what differs.

use scippy_model::ProjectRelativePath;
use serde::Deserialize;

use crate::manifest::ManifestDoc;
use crate::pack::Pack;
use crate::roots::{Prefixes, dir_of, strip_dir, values};
use crate::tables::{KeyPath, TableError, key_paths};

/// What the namespaces of a module come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleNames {
    /// The path of the file without its ending.
    #[default]
    File,
    /// The same, but the package file of a folder stands for the folder. It also hides a file
    /// beside the folder with the same name, because no import can reach that file.
    Package,
    /// One namespace for a folder: the whole module path that an import writes for it.
    Folder,
}

/// The package of the names that the language brings along.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// The module that holds the built-in names.
    pub builtins: String,
}

/// The name and the version of the project, as its manifest gives them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectName {
    pub name: Option<String>,
    pub version: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawSymbols {
    manager: Option<String>,
    #[serde(default)]
    module: ModuleNames,
    #[serde(default)]
    global_parameters: bool,
    #[serde(default)]
    rebinding: bool,
    library: Option<Library>,
    project: Option<RawProject>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProject {
    manifest: String,
    name: Vec<String>,
    version: Vec<String>,
}

#[derive(Debug)]
pub struct SymbolTable {
    /// The package manager of every package. The default is the id of the pack.
    pub manager: String,
    pub module: ModuleNames,
    /// A call in another file can name a parameter, so the parameters of a function that other
    /// files can call have global symbols.
    pub global_parameters: bool,
    /// A name that a container binds twice is one entity: a variable that takes the name of a
    /// parameter, a class or a function is that parameter, class or function.
    pub rebinding: bool,
    /// The package of the built-in names and of the external modules. Without it, each external
    /// module is in the package with its first name.
    pub library: Option<Library>,
    project: Option<ProjectSpec>,
}

#[derive(Debug)]
struct ProjectSpec {
    manifest: String,
    /// The first key with a value counts.
    name: Vec<KeyPath>,
    version: Vec<KeyPath>,
}

impl SymbolTable {
    pub(crate) fn new(raw: RawSymbols, id: &str) -> Result<Self, TableError> {
        let project = raw.project.map(|p| {
            Ok(ProjectSpec {
                manifest: p.manifest,
                name: key_paths(p.name)?,
                version: key_paths(p.version)?,
            })
        });
        Ok(Self {
            manager: raw.manager.unwrap_or_else(|| id.to_owned()),
            module: raw.module,
            global_parameters: raw.global_parameters,
            rebinding: raw.rebinding,
            library: raw.library,
            project: project.transpose()?,
        })
    }

    /// The manifest at the root of a project that names the project.
    pub fn manifest(&self) -> Option<&str> {
        self.project.as_ref().map(|p| p.manifest.as_str())
    }

    /// The name and the version that the document of the manifest gives.
    pub fn project_name(&self, doc: &ManifestDoc) -> ProjectName {
        let first = |keys: &[KeyPath]| {
            let mut found = keys.iter().flat_map(|k| values(&doc.0, k));
            found.find_map(toml::Value::as_str).map(str::to_owned)
        };
        self.project
            .as_ref()
            .map_or_else(ProjectName::default, |spec| ProjectName {
                name: first(&spec.name),
                version: first(&spec.version),
            })
    }
}

impl Pack {
    /// The names of the module of a file, from the outermost to the innermost. The package file
    /// of the project root has none when it stands for its folder. With one namespace for a
    /// folder, the files of the project root have none when no manifest gives a prefix.
    pub fn module_names(&self, path: &ProjectRelativePath, prefixes: &Prefixes) -> Vec<String> {
        let path = path.as_str();
        if self.symbols.module == ModuleNames::Folder {
            return self
                .folder_module(dir_of(path), prefixes)
                .into_iter()
                .collect();
        }
        let stem = match self.package_folder(path) {
            Some(folder) => folder,
            None => self.source_stem(path).unwrap_or(path),
        };
        let names = stem.split('/').filter(|s| !s.is_empty());
        names.map(str::to_owned).collect()
    }

    /// The module path that names the folder `dir`: the prefix of the nearest manifest above and
    /// the folders below it, or the path of the folder.
    fn folder_module(&self, dir: &str, prefixes: &Prefixes) -> Option<String> {
        let (mut names, below) = match prefixes.above(dir) {
            Some((home, prefix)) => (prefix.to_vec(), strip_dir(dir, home).unwrap_or_default()),
            None => (Vec::new(), dir),
        };
        names.extend(
            below
                .split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        );
        (!names.is_empty()).then(|| names.join(self.separator()))
    }

    /// The text between the names of a module path.
    pub fn separator(&self) -> &str {
        self.paths.as_ref().map_or("/", |t| t.separator.as_str())
    }

    /// The path of the package file that would hide the file at `path`.
    pub fn hidden_by(&self, path: &ProjectRelativePath) -> Option<ProjectRelativePath> {
        let package_file = self.paths.as_ref()?.package_file.as_deref()?;
        if self.symbols.module != ModuleNames::Package
            || self.package_folder(path.as_str()).is_some()
        {
            return None;
        }
        let module = self.module_names(path, &Prefixes::default()).join("/");
        ProjectRelativePath::new(&format!("{module}/{package_file}")).ok()
    }

    /// The folder that the file at `path` stands for, when it is a package file.
    fn package_folder<'p>(&self, path: &'p str) -> Option<&'p str> {
        let table = self.paths.as_ref()?;
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        (self.symbols.module == ModuleNames::Package && table.package_file.as_deref() == Some(name))
            .then_some(folder)
    }
}
