//! The search roots of a project: the directories that module paths start from.
//!
//! A pack names the manifests that declare packages and the keys that hold the locations. This
//! module reads those keys. It also adds the implicit roots that the pack lists, for the project
//! and for the directory of each manifest. A manifest can also say what the module paths of its
//! folder start with: that is a prefix.

use std::collections::HashSet;

use scippy_model::ProjectRelativePath;

use crate::manifest::{Document, ManifestDoc};
use crate::pack::Pack;
use crate::tables::{KeyPath, PathTable, Segment};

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

/// The folders whose module paths start with a text of their manifest.
#[derive(Debug, Default)]
pub struct Prefixes(Vec<Prefix>);

#[derive(Debug, PartialEq, Eq)]
struct Prefix {
    home: String,
    /// The text of the manifest, as segments of a module path. It is never empty.
    segments: Vec<String>,
}

impl Pack {
    /// The prefixes of these manifests. A manifest that the pack does not read adds none.
    pub fn prefixes<'m>(
        &self,
        manifests: impl IntoIterator<Item = (&'m ProjectRelativePath, &'m ManifestDoc)>,
    ) -> Prefixes {
        let Some(table) = &self.paths else {
            return Prefixes::default();
        };
        let found = manifests.into_iter().filter_map(|(path, doc)| {
            let path = path.as_str();
            let name = path.rsplit('/').next().unwrap_or("");
            let spec = table.manifests.iter().find(|m| m.file == name)?;
            prefix_of(table, spec.prefix.as_ref()?, &doc.0, dir_of(path))
        });
        Prefixes(found.collect())
    }
}

fn prefix_of(table: &PathTable, key: &KeyPath, doc: &toml::Value, home: &str) -> Option<Prefix> {
    let text = values(doc, key).first()?.as_str()?;
    let segments: Vec<String> = text
        .split(table.separator.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    (!segments.is_empty()).then(|| Prefix {
        home: home.to_owned(),
        segments,
    })
}

impl Prefixes {
    /// The folder of the nearest manifest with a prefix at or above `dir`, and the prefix.
    pub(crate) fn above(&self, mut dir: &str) -> Option<(&str, &[String])> {
        loop {
            if let Some(prefix) = self.0.iter().find(|p| p.home == dir) {
                return Some((&prefix.home, &prefix.segments));
            }
            if dir.is_empty() {
                return None;
            }
            dir = dir_of(dir);
        }
    }

    /// The folder of the longest prefix that the module path `segments` starts with, for the
    /// file at `from`, and the number of segments of the prefix. `Some(Err(()))`: several folders
    /// have it, and none of them holds the file, so none is the certain one.
    pub(crate) fn starting(
        &self,
        segments: &[String],
        from: &str,
    ) -> Option<Result<(&str, usize), ()>> {
        let matching = || self.0.iter().filter(|p| segments.starts_with(&p.segments));
        let length = matching().map(|p| p.segments.len()).max()?;
        let mut longest: Vec<&Prefix> = matching().filter(|p| p.segments.len() == length).collect();
        let holding = longest
            .iter()
            .filter(|p| strip_dir(from, &p.home).is_some())
            .max_by_key(|p| p.home.len());
        if let Some(&nearest) = holding {
            longest = vec![nearest];
        }
        longest.dedup_by(|a, b| a.home == b.home);
        Some(match longest.as_slice() {
            [one] => Ok((&one.home, length)),
            _ => Err(()),
        })
    }
}

#[derive(Debug, Default)]
pub(crate) struct Roots {
    pub prefixes: Prefixes,
    /// The folders of the manifests with a prefix that were not read.
    lost: Vec<String>,
    roots: Vec<Root>,
    /// The names that manifests list as dependencies, in the form of an import name.
    dependencies: HashSet<String>,
}

impl Roots {
    /// Read the manifests. A root with no file below it is dropped, because no module path can
    /// reach it.
    pub fn read(
        table: &PathTable,
        documents: &[Document<'_>],
        lost: Vec<String>,
        is_dir: impl Fn(&str) -> bool,
    ) -> Self {
        let mut roots = Vec::new();
        let mut prefixes = Vec::new();
        let mut dependencies = HashSet::new();
        let mut homes = vec![String::new()];
        for document in documents {
            declared(document, &mut roots, &mut dependencies);
            prefixes.extend(
                document
                    .spec
                    .prefix
                    .as_ref()
                    .and_then(|key| prefix_of(table, key, &document.value, &document.home)),
            );
            homes.push(document.home.clone());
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
        Self {
            prefixes: Prefixes(prefixes),
            lost,
            roots,
            dependencies,
        }
    }

    /// The roots in the order of a search from the file at `path`: the roots above the file,
    /// the nearest first, then the others. A root that a manifest declared comes before an
    /// implicit root of the same depth.
    pub fn for_file(&self, path: &str) -> Vec<&Root> {
        let mut roots: Vec<&Root> = self.roots.iter().collect();
        roots.sort_by_key(|r| (!r.holds(path), std::cmp::Reverse(r.depth()), !r.declared));
        roots
    }

    /// A manifest above the file has a prefix that the run does not know.
    pub fn lost_above(&self, path: &str) -> bool {
        self.lost.iter().any(|home| strip_dir(path, home).is_some())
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

fn declared(document: &Document<'_>, roots: &mut Vec<Root>, dependencies: &mut HashSet<String>) {
    let Document {
        home,
        spec,
        value: doc,
    } = document;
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
