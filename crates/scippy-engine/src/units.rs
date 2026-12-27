//! Units: the files that share their top-level names.
//!
//! Without `[unit]` each file is a unit of its own, and there is nothing to keep. With it, the
//! files of a folder that give their unit the same name are one unit. A unit is written as a
//! [`FileId`], its first file, so a module target of a unit and of a file have one form.
//!
//! An import can name a folder. It means one unit of the folder, the *importable* one: of the units
//! that the pack allows, the one with most files, then the first. The *main* unit of a folder is
//! the importable one, or the only unit of a folder that has no importable one. A unit without a
//! name is neither when the folder has a named one.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use crate::facts::{Binding, LocalDef, Reach, ScopeId};
use crate::inventory::{FileId, Inventory};
use crate::outcome::DefId;
use crate::parsed::ParsedFile;
use crate::paths::{Located, Paths};
use crate::roots::dir_of;

/// The `[unit]` table of a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnitTable {
    #[serde(rename = "of")]
    _of: Grouping,
    /// Units with these names cannot be the target of an import. A name that starts with `*`
    /// stands for every name with that ending.
    #[serde(default)]
    not_imported: Vec<String>,
}

/// What shares top-level names.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Grouping {
    Folder,
}

impl UnitTable {
    fn is_imported(&self, name: Option<&str>) -> bool {
        let Some(name) = name else {
            return true;
        };
        !self
            .not_imported
            .iter()
            .any(|barred| match barred.strip_prefix('*') {
                Some(ending) => name.ends_with(ending),
                None => name == barred,
            })
    }
}

struct Unit {
    /// In file order.
    files: Vec<FileId>,
    name: Option<String>,
    main: bool,
    /// The root-scope declarations of all files by name, in file order. A lookup reads one
    /// entry, however many files the unit has.
    declared: HashMap<String, Vec<DefId>>,
}

/// The units of the files of a project.
pub(crate) struct Units {
    /// The place of the unit of each file.
    of_file: Vec<usize>,
    units: Vec<Unit>,
    /// The importable unit of each folder that has one.
    importable: HashMap<String, FileId>,
}

impl Units {
    /// The units of the files, or `None` for a pack without `[unit]`.
    pub fn of(inventory: &Inventory, files: &[ParsedFile]) -> Option<Self> {
        let table = inventory.pack().unit.as_ref()?;
        let mut of_file = Vec::with_capacity(files.len());
        let mut units: Vec<Unit> = Vec::new();
        let mut places = HashMap::new();
        let mut folders: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for file in files {
            let dir = dir_of(inventory.file(file.id()).path().as_str());
            let name = file.facts().unit_name.as_ref().map(|(_, n)| n.as_str());
            let place = *places.entry((dir, name)).or_insert_with(|| {
                folders.entry(dir).or_default().push(units.len());
                units.push(Unit {
                    files: Vec::new(),
                    name: name.map(str::to_owned),
                    main: false,
                    declared: HashMap::new(),
                });
                units.len() - 1
            });
            units[place].files.push(file.id());
            declare(&mut units[place].declared, file);
            of_file.push(place);
        }
        let mut importable = HashMap::new();
        for (dir, here) in folders {
            // A file that gives no name, such as an empty one, must not change the unit of the
            // others: units without a name count only in a folder that has no other one.
            let named = here.iter().any(|p| units[*p].name.is_some());
            let here: Vec<usize> = here
                .into_iter()
                .filter(|p| !named || units[*p].name.is_some())
                .collect();
            // The units of a folder are in the order of their first files: the first one wins.
            let chosen = here
                .iter()
                .copied()
                .filter(|p| table.is_imported(units[*p].name.as_deref()))
                .min_by_key(|p| std::cmp::Reverse(units[*p].files.len()));
            if let Some(place) = chosen {
                importable.insert(dir.to_owned(), units[place].files[0]);
            }
            let only = (here.len() == 1).then(|| here[0]);
            if let Some(place) = chosen.or(only) {
                units[place].main = true;
            }
        }
        Some(Self {
            of_file,
            units,
            importable,
        })
    }

    fn unit(&self, file: FileId) -> &Unit {
        &self.units[self.of_file[file.index()]]
    }

    /// The file that stands for the unit of `file`.
    pub fn id(&self, file: FileId) -> FileId {
        self.unit(file).files[0]
    }

    /// The files of the unit of `file`, in file order.
    pub fn files(&self, file: FileId) -> &[FileId] {
        &self.unit(file).files
    }

    /// The root-scope declarations of `name` in the unit of `file`. Imports are none.
    pub fn declared(&self, file: FileId, name: &str) -> &[DefId] {
        self.unit(file)
            .declared
            .get(name)
            .map_or(&[], Vec::as_slice)
    }

    pub fn is_main(&self, file: FileId) -> bool {
        self.unit(file).main
    }

    /// A folder with an importable unit is that unit.
    pub fn enter(&self, found: Located) -> Located {
        match found {
            Located::Folder(dir) => match self.importable.get(&dir) {
                Some(unit) => Located::File(*unit),
                None => Located::Folder(dir),
            },
            found => found,
        }
    }
}

/// Add the root-scope declarations of a file to those of its unit.
fn declare(declared: &mut HashMap<String, Vec<DefId>>, file: &ParsedFile) {
    let facts = file.facts();
    for local in facts.def_ids() {
        let def = facts.def(local);
        let top = def.scope == ScopeId::ROOT
            && !matches!(def.reach, Reach::Member)
            && !matches!(def.binding, Binding::Imported(_))
            && !def.replaced;
        if top {
            let id = DefId {
                file: file.id(),
                local,
            };
            declared.entry(def.name.clone()).or_default().push(id);
        }
    }
}

/// Give each import with no written name the name of its target: the name of the unit that the
/// path finds, or else the last name of the path without its version.
pub(crate) fn name_imports(inventory: &Inventory, units: Option<&Units>, files: &mut [ParsedFile]) {
    let Some(paths) = Paths::new(inventory) else {
        return;
    };
    let mark = inventory
        .pack()
        .paths
        .as_ref()
        .and_then(|p| p.version_mark.as_deref());
    let mut names: Vec<(FileId, LocalDef, String)> = Vec::new();
    for file in files.iter() {
        let facts = file.facts();
        for local in facts.def_ids() {
            let Binding::Imported(import) = &facts.def(local).binding else {
                continue;
            };
            if !import.named_by_target {
                continue;
            }
            let written = units.and_then(|units| {
                match units.enter(paths.locate(file.id(), &import.module)) {
                    Located::File(unit) => units.unit(unit).name.clone(),
                    _ => None,
                }
            });
            let name = written.or_else(|| name_of_path(&paths.segments(&import.module), mark));
            names.extend(name.map(|name| (file.id(), local, name)));
        }
    }
    for (file, local, name) in names {
        files[file.index()].facts_mut().rename(local, name);
    }
}

/// The name that a module path gives: its last segment. With a version mark, a last segment that
/// is a version is no name, and neither is a version after a dot.
fn name_of_path(segments: &[String], mark: Option<&str>) -> Option<String> {
    let is_version = |text: &str| {
        mark.and_then(|mark| text.strip_prefix(mark))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut segments = segments.iter().rev();
    let mut last = segments.next()?;
    if is_version(last) {
        last = segments.next().unwrap_or(last);
    }
    match last.rsplit_once('.') {
        Some((name, version)) if is_version(version) => Some(name.to_owned()),
        _ => Some(last.clone()),
    }
}
