//! The packages of a project: the name of each package, the file with its first module, and the
//! packages that its code can use.
//!
//! A package can use another package of the project only when its manifest names the folder of that
//! package. A dependency without a folder comes from outside, also when the project holds a package
//! of the same name.

use std::collections::HashMap;

use crate::inventory::ManifestFile;
use crate::roots::{dir_of, join, place, values};
use crate::tables::{PackageSpec, PathTable};

/// What a package can use under one name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Package {
    /// The file with the first module of a package of the project.
    Entry(String),
    /// A package outside the project.
    Outside,
}

#[derive(Debug, Default)]
pub(crate) struct Packages {
    /// The names that the code of a folder can use, by the folder of the manifest.
    by_home: HashMap<String, HashMap<String, Package>>,
}

struct Doc<'a> {
    home: String,
    value: toml::Value,
    spec: &'a PackageSpec,
}

impl Doc<'_> {
    fn text(&self, keys: &crate::tables::KeyPath) -> Option<String> {
        let found = values(&self.value, keys);
        found.first()?.as_str().map(str::to_owned)
    }

    fn name(&self) -> Option<String> {
        self.spec.name.iter().find_map(|k| self.text(k))
    }

    fn entry(&self) -> String {
        let written = self.text(&self.spec.entry);
        let entry = written.as_deref().unwrap_or(&self.spec.default_entry);
        place(&self.home, entry).unwrap_or_default()
    }
}

/// The form of a package name in code.
fn in_code(name: &str) -> String {
    name.replace('-', "_")
}

impl Packages {
    /// Read the packages from the manifests. A manifest that is not valid is a loss that
    /// [`crate::roots::Roots::read`] reports.
    pub fn read(table: &PathTable, manifests: &[ManifestFile]) -> Self {
        let docs: Vec<Doc<'_>> = manifests
            .iter()
            .filter_map(|m| {
                let name = m.path.as_str().rsplit('/').next().unwrap_or("");
                let spec = table.manifests.iter().find(|s| s.file == name)?;
                Some(Doc {
                    home: dir_of(m.path.as_str()).to_owned(),
                    value: toml::from_str(&m.text).ok()?,
                    spec: spec.packages.as_ref()?,
                })
            })
            .collect();
        let by_folder: HashMap<&str, &Doc<'_>> =
            docs.iter().map(|d| (d.home.as_str(), d)).collect();
        let by_home = docs
            .iter()
            .filter_map(|d| Some((d.home.clone(), usable(d, &d.name()?, &by_folder))))
            .collect();
        Self { by_home }
    }

    /// The package that `name` stands for in the file at `path`. The second value says whether the
    /// file belongs to a package, so that its manifest lists every name.
    pub fn named(&self, path: &str, name: &str) -> (Option<&Package>, bool) {
        let mut dir = dir_of(path);
        loop {
            if let Some(names) = self.by_home.get(dir) {
                return (names.get(name), true);
            }
            if dir.is_empty() {
                return (None, false);
            }
            dir = dir_of(dir);
        }
    }
}

/// The names that the code of a package can use: its own name, and its dependencies.
fn usable(doc: &Doc<'_>, name: &str, all: &HashMap<&str, &Doc<'_>>) -> HashMap<String, Package> {
    let mut names = HashMap::new();
    names.insert(in_code(name), Package::Entry(doc.entry()));
    for keys in &doc.spec.dependencies {
        for table in values(&doc.value, keys)
            .into_iter()
            .filter_map(toml::Value::as_table)
        {
            for (key, dependency) in table {
                let folder = folder_of(doc, key, dependency, all);
                let package = folder
                    .and_then(|f| all.get(f.as_str()))
                    .map_or(Package::Outside, |d| Package::Entry(d.entry()));
                names.insert(in_code(key), package);
            }
        }
    }
    names
}

/// The folder of the package of a dependency, when a manifest names one inside the project.
fn folder_of(
    doc: &Doc<'_>,
    key: &str,
    dependency: &toml::Value,
    all: &HashMap<&str, &Doc<'_>>,
) -> Option<String> {
    let spec = doc.spec;
    if let Some(folder) = dependency.get(&spec.folder).and_then(toml::Value::as_str) {
        return place(&doc.home, folder);
    }
    let shared = dependency.get(&spec.is_shared)?.as_bool()?;
    let mut dir = shared.then_some(doc.home.as_str())?;
    loop {
        let above = all.get(dir).copied();
        let entry = above.and_then(|d| {
            let tables = values(&d.value, &spec.shared);
            tables.first()?.get(key).cloned()
        });
        if let Some(entry) = entry {
            let folder = entry.get(&spec.folder)?.as_str()?;
            return place(dir, folder);
        }
        if dir.is_empty() {
            return None;
        }
        dir = dir_of(dir);
    }
}

/// The path of the file of a module that a file declares: the folder and the name of the module.
pub(crate) fn module_candidates(table: &PathTable, dir: &str, name: &str) -> Vec<String> {
    table
        .templates
        .iter()
        .map(|t| join(dir, &t.fill(name)))
        .collect()
}
