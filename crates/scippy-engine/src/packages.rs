//! The packages of a project: the name of each package, the file with its first module, and the
//! packages that its code can use.
//!
//! A package can use another package of the project only when its manifest names the folder of that
//! package. A dependency without a folder comes from outside, also when the project holds a package
//! of the same name.

use std::collections::HashMap;

use crate::manifest::Document;
use crate::roots::{dir_of, join, place, values};
use crate::tables::{PackageSpec, PathTable, RequirementSpec};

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
    /// The packages that a manifest requires from outside the project, by its folder.
    required: HashMap<String, Vec<Requirement>>,
    /// The name in code of each package, by the folder of its manifest.
    own: HashMap<String, String>,
}

#[derive(Debug)]
struct Requirement {
    name: String,
    version: String,
    /// The parts of the name. Each reference to a module outside the project compares them, so
    /// the name is cut once, when the manifest is read.
    segments: Vec<String>,
}

struct Doc<'a> {
    home: String,
    value: &'a toml::Value,
    spec: &'a PackageSpec,
}

impl Doc<'_> {
    fn text(&self, keys: &crate::tables::KeyPath) -> Option<String> {
        let found = values(self.value, keys);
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
    /// Read the packages from the manifests.
    pub fn read(table: &PathTable, documents: &[Document<'_>]) -> Self {
        let docs: Vec<Doc<'_>> = documents
            .iter()
            .filter_map(|d| {
                Some(Doc {
                    home: d.home.clone(),
                    value: &d.value,
                    spec: d.spec.packages.as_ref()?,
                })
            })
            .collect();
        let by_folder: HashMap<&str, &Doc<'_>> =
            docs.iter().map(|d| (d.home.as_str(), d)).collect();
        let by_home = docs
            .iter()
            .filter_map(|d| Some((d.home.clone(), usable(d, &d.name()?, &by_folder))))
            .collect();
        let required = documents
            .iter()
            .filter_map(|d| {
                let spec = d.spec.requirements.as_ref()?;
                let list = requirements(spec, &d.value, &table.separator);
                Some((d.home.clone(), list))
            })
            .collect();
        let own = docs
            .iter()
            .filter_map(|d| Some((d.home.clone(), in_code(&d.name()?))));
        Self {
            by_home,
            required,
            own: own.collect(),
        }
    }

    /// The name in code of the package with its manifest in `home`.
    pub fn library(&self, home: &str) -> Option<&str> {
        self.own.get(home).map(String::as_str)
    }

    /// The folder of the manifest of the package that holds the file at `path`.
    pub fn home_of(&self, path: &str) -> Option<&str> {
        let mut dir = dir_of(path);
        loop {
            if let Some((home, _)) = self.own.get_key_value(dir) {
                return Some(home);
            }
            if dir.is_empty() {
                return None;
            }
            dir = dir_of(dir);
        }
    }

    /// The name and the version of the package outside the project that holds the module path
    /// `segments`: the longest requirement of the nearest manifest above the file that the path
    /// starts with.
    pub fn required(&self, path: &str, segments: &[String]) -> Option<(String, String)> {
        let list = nearest(&self.required, path)?;
        let starts = |r: &&Requirement| !r.segments.is_empty() && segments.starts_with(&r.segments);
        let longest = list.iter().filter(starts).max_by_key(|r| r.name.len())?;
        Some((longest.name.clone(), longest.version.clone()))
    }

    /// The package that `name` stands for in the file at `path`. The second value says whether the
    /// file belongs to a package, so that its manifest lists every name.
    pub fn named(&self, path: &str, name: &str) -> (Option<&Package>, bool) {
        match nearest(&self.by_home, path) {
            Some(names) => (names.get(name), true),
            None => (None, false),
        }
    }
}

/// What the nearest folder above the file at `path` has.
fn nearest<'m, T>(by_home: &'m HashMap<String, T>, path: &str) -> Option<&'m T> {
    let mut dir = dir_of(path);
    loop {
        if let Some(found) = by_home.get(dir) {
            return Some(found);
        }
        if dir.is_empty() {
            return None;
        }
        dir = dir_of(dir);
    }
}

fn requirements(spec: &RequirementSpec, doc: &toml::Value, separator: &str) -> Vec<Requirement> {
    let lists = values(doc, &spec.list).into_iter();
    lists
        .filter_map(toml::Value::as_array)
        .flatten()
        .filter_map(|one| {
            let text = |key: &str| one.get(key).and_then(toml::Value::as_str);
            let name = text(&spec.name)?.to_owned();
            let parts = name.split(separator).filter(|s| !s.is_empty());
            Some(Requirement {
                segments: parts.map(str::to_owned).collect(),
                version: text(&spec.version).unwrap_or_default().to_owned(),
                name,
            })
        })
        .collect()
}

/// The names that the code of a package can use: its own name, and its dependencies.
fn usable(doc: &Doc<'_>, name: &str, all: &HashMap<&str, &Doc<'_>>) -> HashMap<String, Package> {
    let mut names = HashMap::new();
    names.insert(in_code(name), Package::Entry(doc.entry()));
    for keys in &doc.spec.dependencies {
        for table in values(doc.value, keys)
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
            let tables = values(d.value, &spec.shared);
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
