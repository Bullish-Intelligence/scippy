//! Lookup by path: a module path, a text of segments, to a file of the inventory.
//!
//! The pack lists the steps of the lookup in order. The first step that decides gives the answer:
//! a name outside the project, a root that holds the file, or the directory above the package of
//! the importing file. A path that climbs from the importing file skips the steps. So does a path
//! that starts with the prefix of a manifest: only the folder of that manifest can hold it.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::inventory::{FileId, Inventory};
use crate::outcome::{Listing, Outside};
use crate::roots::{Root, dir_of, join, strip_dir};
use crate::tables::{PathTable, Step};

/// What a module path names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Located {
    /// A file of the inventory.
    File(FileId),
    /// A folder of modules with no file of its own. It is a namespace package: a name in it is a
    /// file or a folder below it.
    Folder(String),
    /// A module that lies outside the project: the pack lists it, or no file and no folder of the
    /// inventory has its first name.
    Outside(Outside),
    /// No step finds a file, and the project holds the first name somewhere. The module can be a
    /// file that the lookup did not find.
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

    /// The file, the folder, or the outside name that `module` names in the file `from`. A file
    /// of any step wins over a folder of a step before it.
    pub fn locate(&self, from: FileId, module: &str) -> Located {
        if module.starts_with(self.table.climb) {
            return self.climb(from, module);
        }
        let segments = self.segments(module);
        let Some(first) = segments.first() else {
            return Located::Missing;
        };
        let path = self.inventory.file(from).path().as_str();
        let prefixes = &self.inventory.roots().prefixes;
        match prefixes.starting(&segments, path) {
            Some(Ok((home, length))) => return self.below_prefix(home, &segments[length..]),
            Some(Err(())) => return Located::Missing,
            None => {}
        }
        let mut folder = None;
        for step in &self.table.steps {
            let (file, found_folder) = match step {
                Step::External
                    if self.table.external.contains(first.as_str())
                        && (self.table.loaded.contains(first.as_str())
                            || !self.above(from, &segments[..1])) =>
                {
                    let outside = Outside::new(segments, None, Listing::Listed);
                    return Located::Outside(outside);
                }
                Step::External => (None, None),
                Step::Roots => (
                    self.in_roots(from, &segments),
                    self.folder_in_roots(from, &segments),
                ),
                Step::PackageParent if self.inventory.roots().is_dependency(first) => (None, None),
                Step::PackageParent => match self.package_parent(from) {
                    Some(dir) => (
                        self.file_in(&dir, &segments),
                        self.folder_in(&dir, &segments),
                    ),
                    None => (None, None),
                },
            };
            if let Some(file) = file {
                return Located::File(file);
            }
            folder = folder.or(found_folder);
        }
        if let Some(dir) = folder {
            return Located::Folder(dir);
        }
        // The path can be one of a prefix that was lost with its manifest.
        if self.inventory.roots().lost_above(path) {
            return Located::Missing;
        }
        let package = self.inventory.packages().required(path, &segments);
        if package.is_none() && self.inventory.holds_name(first) {
            return Located::Missing;
        }
        let outside = Outside::new(segments, None, Listing::Unlisted);
        Located::Outside(outside.in_package(package))
    }

    /// The module path `rest` below the folder `home` of a prefix: a file, a folder, or nothing.
    /// A folder whose nearest prefix is not the one of `home` has other module paths.
    fn below_prefix(&self, home: &str, rest: &[String]) -> Located {
        let prefixes = &self.inventory.roots().prefixes;
        let of_home = |dir: &str| prefixes.above(dir).is_some_and(|(near, _)| near == home);
        if let Some(file) = self.file_in(home, rest) {
            let dir = dir_of(self.inventory.file(file).path().as_str());
            return if of_home(dir) {
                Located::File(file)
            } else {
                Located::Missing
            };
        }
        let dir = join(home, &rest.join("/"));
        if self.inventory.is_dir(&dir) && of_home(&dir) {
            Located::Folder(dir)
        } else {
            Located::Missing
        }
    }

    /// The name `name` inside the folder `dir`: a file, or a folder.
    pub fn child_of_folder(&self, dir: &str, name: &str) -> Located {
        let file = self
            .table
            .templates
            .iter()
            .find_map(|t| self.inventory.id_of(&join(dir, &t.fill(name))));
        match file {
            Some(file) => Located::File(file),
            None if self.inventory.is_dir(&join(dir, name)) => Located::Folder(join(dir, name)),
            None => Located::Missing,
        }
    }

    /// The module `name` inside the module of the file `module`.
    pub fn child(&self, module: FileId, name: &str) -> Option<FileId> {
        let (root, mut segments) = self.module_path(module)?;
        segments.push(name.to_owned());
        self.file_in(&root, &segments)
    }

    /// The names of a module path.
    pub fn segments(&self, module: &str) -> Vec<String> {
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

    /// The nearest root above the file holds a file for the segments.
    fn above(&self, from: FileId, segments: &[String]) -> bool {
        let path = self.inventory.file(from).path().as_str();
        let roots = self.inventory.roots().for_file(path);
        roots
            .iter()
            .find(|root| root.holds(path))
            .is_some_and(|root| self.file_in(&root.dir, segments).is_some())
    }

    fn folder_in_roots(&self, from: FileId, segments: &[String]) -> Option<String> {
        let path = self.inventory.file(from).path().as_str();
        let roots = self.inventory.roots().for_file(path);
        roots
            .iter()
            .find_map(|root| self.folder_in(&root.dir, segments))
    }

    /// The folder that the segments name below `root`.
    fn folder_in(&self, root: &str, segments: &[String]) -> Option<String> {
        if segments.is_empty() {
            return None;
        }
        let dir = join(root, &segments.join("/"));
        self.inventory.is_dir(&dir).then_some(dir)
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
        let package_file = self.table.package_file.as_deref();
        while package_file.is_some_and(|f| self.inventory.id_of(&join(&dir, f)).is_some()) {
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
            .as_deref()
            .map(|f| f.rsplit_once('.').map_or(f, |s| s.0));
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
                if segments.len() > 1 && segments.last().map(String::as_str) == stem {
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
    fn climb(&self, from: FileId, module: &str) -> Located {
        let dots = module
            .chars()
            .take_while(|c| *c == self.table.climb)
            .count();
        let rest = &module[dots * self.table.climb.len_utf8()..];
        let Some((root, mut segments)) = self.module_path(from) else {
            return Located::Missing;
        };
        let name = self
            .inventory
            .file(from)
            .path()
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or("");
        if self.table.package_file.as_deref() != Some(name) {
            segments.pop();
        }
        for _ in 1..dots {
            segments.pop();
        }
        segments.extend(self.segments(rest));
        match self.file_in(&root, &segments) {
            Some(file) => Located::File(file),
            None => self
                .folder_in(&root, &segments)
                .map_or(Located::Missing, Located::Folder),
        }
    }
}
