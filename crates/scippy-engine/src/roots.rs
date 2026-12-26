//! The search roots of a project: the directories that module paths start from.
//!
//! A pack names the manifests that declare packages and the keys that hold the locations. This
//! module reads those keys. It also adds the implicit roots that the pack lists, for the project
//! and for the directory of each manifest.

use std::collections::HashSet;

use scippy_model::{InputLoss, LossReason};

use crate::inventory::ManifestFile;
use crate::tables::{KeyPath, ManifestSpec, PathTable, Segment};

/// A directory that module paths start from. The empty text is the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Root {
    pub dir: String,
    /// A manifest named the directory. The pack did not list it as implicit.
    pub declared: bool,
}

impl Root {
    /// The root holds the file at `path`.
    pub fn holds(&self, path: &str) -> bool {
        strip_dir(path, &self.dir).is_some()
    }

    fn depth(&self) -> usize {
        self.dir.split('/').filter(|s| !s.is_empty()).count()
    }
}

/// The path below a directory, or `None` when the path does not lie below it.
pub(crate) fn strip_dir<'p>(path: &'p str, dir: &str) -> Option<&'p str> {
    if dir.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(dir)?.strip_prefix('/')
    }
}

pub(crate) fn join(dir: &str, rest: &str) -> String {
    match (dir.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_owned(),
        (false, true) => dir.to_owned(),
        (false, false) => format!("{dir}/{rest}"),
    }
}

/// The directory of a path, or the empty text for a file of the project root.
pub(crate) fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

#[derive(Debug, Default)]
pub(crate) struct Roots {
    roots: Vec<Root>,
    /// The names that manifests list as dependencies, in the form of an import name.
    dependencies: HashSet<String>,
}

impl Roots {
    /// Read the manifests. A manifest that is not valid TOML is a loss. A root with no file
    /// below it is dropped, because no module path can reach it.
    pub fn read(
        table: &PathTable,
        manifests: &[ManifestFile],
        is_dir: impl Fn(&str) -> bool,
    ) -> (Self, Vec<InputLoss>) {
        let mut roots = Vec::new();
        let mut dependencies = HashSet::new();
        let mut losses = Vec::new();
        let mut homes = vec![String::new()];
        for manifest in manifests {
            let name = manifest.path.as_str().rsplit('/').next().unwrap_or("");
            let Some(spec) = table.manifests.iter().find(|m| m.file == name) else {
                continue;
            };
            let home = dir_of(manifest.path.as_str()).to_owned();
            match toml::from_str::<toml::Value>(&manifest.text) {
                Ok(doc) => {
                    declared(spec, &doc, &home, &mut roots, &mut dependencies);
                    homes.push(home);
                }
                Err(_) => losses.push(InputLoss::at(
                    manifest.path.clone(),
                    LossReason::ManifestError,
                )),
            }
        }
        homes.sort();
        homes.dedup();
        for home in &homes {
            for implicit in &table.implicit_roots {
                roots.extend(place(home, implicit).map(|dir| Root {
                    dir,
                    declared: false,
                }));
            }
        }
        let mut seen = HashSet::new();
        roots.retain(|r| (r.dir.is_empty() || is_dir(&r.dir)) && seen.insert(r.dir.clone()));
        (
            Self {
                roots,
                dependencies,
            },
            losses,
        )
    }

    /// The roots in the order of a search from the file at `path`: the roots above the file,
    /// the nearest first, then the others. A root that a manifest declared comes before an
    /// implicit root of the same depth.
    pub fn for_file(&self, path: &str) -> Vec<&Root> {
        let mut roots: Vec<&Root> = self.roots.iter().collect();
        roots.sort_by_key(|r| (!r.holds(path), std::cmp::Reverse(r.depth()), !r.declared));
        roots
    }

    /// A manifest lists the first segment of a module path as a dependency.
    pub fn is_dependency(&self, name: &str) -> bool {
        self.dependencies.contains(&import_form(name))
    }
}

/// The form of a name that compares equal for `my-pkg`, `my.pkg`, and `My_Pkg`.
fn import_form(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c == '-' || c == '.' {
                '_'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

/// The directory that `value` names, relative to `home`. A value that leaves the project names none.
pub(crate) fn place(home: &str, value: &str) -> Option<String> {
    let mut parts: Vec<&str> = home.split('/').filter(|s| !s.is_empty()).collect();
    for part in value.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

fn declared(
    spec: &ManifestSpec,
    doc: &toml::Value,
    home: &str,
    roots: &mut Vec<Root>,
    dependencies: &mut HashSet<String>,
) {
    for key in &spec.roots {
        for text in strings(&values(doc, key)) {
            roots.extend(place(home, text).map(|dir| Root {
                dir,
                declared: true,
            }));
        }
    }
    for key in &spec.package_parents {
        for text in strings(&values(doc, key)) {
            let parent = text
                .trim_end_matches('/')
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            roots.extend(place(home, parent).map(|dir| Root {
                dir,
                declared: true,
            }));
        }
    }
    for key in &spec.dependencies {
        for value in values(doc, key) {
            dependencies.extend(requirement_names(value));
        }
    }
}

/// The values that a key path reaches.
pub(crate) fn values<'d>(doc: &'d toml::Value, path: &KeyPath) -> Vec<&'d toml::Value> {
    let mut found = vec![doc];
    for segment in &path.0 {
        found = found
            .into_iter()
            .flat_map(|v| match (segment, v) {
                (Segment::Key(k), toml::Value::Table(t)) => t.get(k).into_iter().collect(),
                (Segment::Each, toml::Value::Array(a)) => a.iter().collect(),
                (Segment::Each, toml::Value::Table(t)) => t.values().collect(),
                _ => Vec::new(),
            })
            .collect();
    }
    found
}

/// The texts of values that are a text or a list of texts.
fn strings<'d>(values: &[&'d toml::Value]) -> Vec<&'d str> {
    values
        .iter()
        .flat_map(|v| match v {
            toml::Value::String(s) => vec![s.as_str()],
            toml::Value::Array(a) => a.iter().filter_map(toml::Value::as_str).collect(),
            _ => Vec::new(),
        })
        .collect()
}

/// The names of a list of requirement texts, or the keys of a table of requirements.
fn requirement_names(value: &toml::Value) -> Vec<String> {
    match value {
        toml::Value::Array(items) => items
            .iter()
            .filter_map(toml::Value::as_str)
            .map(|req| {
                req.chars()
                    .take_while(|c| c.is_alphanumeric() || "_.-".contains(*c))
                    .collect::<String>()
            })
            .map(|name| import_form(&name))
            .collect(),
        toml::Value::Table(table) => table.keys().map(|k| import_form(k)).collect(),
        _ => Vec::new(),
    }
}
