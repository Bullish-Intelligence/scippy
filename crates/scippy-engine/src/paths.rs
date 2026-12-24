//! Lookup by path: a module path, a text of segments, to a file of the inventory.
//!
//! The pack lists the steps of the lookup in order. The first step that decides gives the answer:
//! a name outside the project, a root that holds the file, or the directory above the package of
//! the importing file. A path that climbs from the importing file skips the steps.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::inventory::{FileId, Inventory};
use crate::roots::{Root, dir_of, join, strip_dir};
use crate::tables::{PathTable, Step};

/// What a module path names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Located {
    /// A file of the inventory.
    File(FileId),
    /// A name that the pack lists as outside the project.
    External,
    /// No step finds a file.
    Missing,
}

/// The module path of a file: the root that holds it and the segments below the root.
type ModulePath = (String, Vec<String>);

pub(crate) struct Paths<'a> {
    table: &'a PathTable,
    inventory: &'a Inventory,
    module_paths: RefCell<HashMap<FileId, Option<ModulePath>>>,
}

impl<'a> Paths<'a> {
    /// The lookup of the inventory, or `None` for a pack with no module paths.
    pub fn new(inventory: &'a Inventory) -> Option<Self> {
        Some(Self {
            table: inventory.pack().paths.as_ref()?,
            inventory,
            module_paths: RefCell::new(HashMap::new()),
        })
    }

    /// The file or the outside name that `module` names in the file `from`.
    pub fn locate(&self, from: FileId, module: &str) -> Located {
        if module.starts_with(self.table.climb) {
            return self
                .climb(from, module)
                .map_or(Located::Missing, Located::File);
        }
        let segments = self.segments(module);
        let Some(first) = segments.first() else {
            return Located::Missing;
        };
        for step in &self.table.steps {
            let found = match step {
                Step::External if self.table.external.contains(first.as_str()) => {
                    return Located::External;
                }
                Step::External => None,
                Step::Roots => self.in_roots(from, &segments),
                Step::PackageParent if self.inventory.roots().is_dependency(first) => None,
                Step::PackageParent => self
                    .package_parent(from)
                    .and_then(|dir| self.file_in(&dir, &segments)),
            };
            if let Some(file) = found {
                return Located::File(file);
            }
        }
        Located::Missing
    }

    /// The module `name` inside the module of the file `module`.
    pub fn child(&self, module: FileId, name: &str) -> Option<FileId> {
        let (root, mut segments) = self.module_path(module)?;
        segments.push(name.to_owned());
        self.file_in(&root, &segments)
    }

    fn segments(&self, module: &str) -> Vec<String> {
        module
            .split(self.table.separator.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn in_roots(&self, from: FileId, segments: &[String]) -> Option<FileId> {
        let path = self.inventory.file(from).path().as_str();
        let roots = self.inventory.roots().for_file(path);
        roots
            .iter()
            .find_map(|root| self.file_in(&root.dir, segments))
    }

    /// The file that the segments name below `root`.
    fn file_in(&self, root: &str, segments: &[String]) -> Option<FileId> {
        if segments.is_empty() {
            return None;
        }
        let path = segments.join("/");
        self.table
            .templates
            .iter()
            .find_map(|t| self.inventory.id_of(&join(root, &t.fill(&path))))
    }

    /// The nearest directory above the file that holds no package file.
    fn package_parent(&self, from: FileId) -> Option<String> {
        let mut dir = dir_of(self.inventory.file(from).path().as_str()).to_owned();
        while self
            .inventory
            .id_of(&join(&dir, &self.table.package_file))
            .is_some()
        {
            if dir.is_empty() {
                return None;
            }
            dir = dir_of(&dir).to_owned();
        }
        Some(dir)
    }

    /// The roots that a module path of the file can start from, with the steps that name roots.
    fn candidate_roots(&self, file: FileId) -> Vec<String> {
        let path = self.inventory.file(file).path().as_str();
        let mut dirs = Vec::new();
        for step in &self.table.steps {
            match step {
                Step::Roots => dirs.extend(
                    self.inventory
                        .roots()
                        .for_file(path)
                        .iter()
                        .map(|r: &&Root| r.dir.clone()),
                ),
                Step::PackageParent => dirs.extend(self.package_parent(file)),
                Step::External => {}
            }
        }
        dirs
    }

    /// The module path of a file, found from the first root that gives the file back.
    fn module_path(&self, file: FileId) -> Option<ModulePath> {
        if let Some(known) = self.module_paths.borrow().get(&file) {
            return known.clone();
        }
        let found = self.find_module_path(file);
        self.module_paths.borrow_mut().insert(file, found.clone());
        found
    }

    fn find_module_path(&self, file: FileId) -> Option<ModulePath> {
        let path = self.inventory.file(file).path().as_str();
        let stem = self
            .table
            .package_file
            .rsplit_once('.')
            .map_or(self.table.package_file.as_str(), |s| s.0);
        for root in self.candidate_roots(file) {
            let Some(inner) = strip_dir(path, &root) else {
                continue;
            };
            for template in &self.table.templates {
                let Some(middle) = inner
                    .strip_prefix(&template.before)
                    .and_then(|r| r.strip_suffix(&template.after))
                else {
                    continue;
                };
                let mut segments: Vec<String> = middle
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                if segments.len() > 1 && segments.last().is_some_and(|s| s == stem) {
                    segments.pop();
                }
                if self.file_in(&root, &segments) == Some(file) {
                    return Some((root, segments));
                }
            }
        }
        None
    }

    /// A path that starts with climb marks: climb one package for each mark after the first, then go down.
    fn climb(&self, from: FileId, module: &str) -> Option<FileId> {
        let dots = module
            .chars()
            .take_while(|c| *c == self.table.climb)
            .count();
        let rest = &module[dots * self.table.climb.len_utf8()..];
        let (root, mut segments) = self.module_path(from)?;
        let name = self
            .inventory
            .file(from)
            .path()
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or("");
        if name != self.table.package_file {
            segments.pop();
        }
        for _ in 1..dots {
            segments.pop();
        }
        segments.extend(self.segments(rest));
        self.file_in(&root, &segments)
    }
}
