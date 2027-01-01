//! The inventory: every file that the pack claims, read once and sealed.
//!
//! A [`FileId`] comes from an inventory and names a file of it. No other code makes one, so an
//! id never dangles. The inventory holds the text of each file, so no later stage reads a file
//! again.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use scippy_model::{InputLoss, LossReason, LossScope, ProjectRelativePath, sha256_hex};

use crate::manifest::Document;
use crate::mirror::Mirror;
use crate::native::{Build, Naming, builds};
use crate::pack::{Claim, Pack};
use crate::packages::Packages;
use crate::roots::{Roots, dir_of};

/// A file of an inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(u32);

impl FileId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// A file as a caller read it from the project.
#[derive(Clone, Debug)]
pub struct RawFile {
    pub path: ProjectRelativePath,
    pub bytes: Vec<u8>,
}

/// A source file of the inventory.
#[derive(Debug)]
pub struct SourceFile {
    path: ProjectRelativePath,
    text: Arc<str>,
    sha256: String,
}

impl SourceFile {
    pub fn path(&self) -> &ProjectRelativePath {
        &self.path
    }

    pub fn text(&self) -> &Arc<str> {
        &self.text
    }

    /// The SHA-256 of the bytes that the run read.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// A manifest of the inventory.
#[derive(Debug)]
pub(crate) struct ManifestFile {
    pub path: ProjectRelativePath,
    pub text: String,
}

/// Two files with one path.
#[derive(Debug, PartialEq, Eq)]
pub struct DuplicatePath(pub ProjectRelativePath);

impl fmt::Display for DuplicatePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the input holds the path {} twice", self.0)
    }
}

impl std::error::Error for DuplicatePath {}

pub struct Inventory {
    pack: Arc<Pack>,
    files: Vec<SourceFile>,
    by_path: HashMap<String, FileId>,
    manifests: Vec<ManifestFile>,
    roots: Roots,
    packages: Packages,
    /// The native modules that the manifests build.
    builds: Vec<Build>,
    /// The files that stand for native modules, by path.
    mirrors: HashMap<String, Mirror>,
    /// Every folder that holds a file of the inventory, below it or deeper. The project root is one.
    dirs: HashSet<String>,
    /// The name of every folder and of every file, without its extension, of the inventory.
    names: HashSet<String>,
    losses: Vec<InputLoss>,
}

impl Inventory {
    /// The files that `pack` claims, in the order of their paths. A file that is not valid UTF-8
    /// is a loss, and the inventory does not hold it.
    pub fn new(pack: Arc<Pack>, mut raw: Vec<RawFile>) -> Result<Self, DuplicatePath> {
        raw.sort_by(|a, b| a.path.cmp(&b.path));
        if let Some(pair) = raw.windows(2).find(|w| w[0].path == w[1].path) {
            return Err(DuplicatePath(pair[0].path.clone()));
        }
        let mut inventory = Self {
            pack,
            files: Vec::new(),
            by_path: HashMap::new(),
            manifests: Vec::new(),
            roots: Roots::default(),
            packages: Packages::default(),
            builds: Vec::new(),
            mirrors: HashMap::new(),
            dirs: HashSet::new(),
            names: HashSet::new(),
            losses: Vec::new(),
        };
        for file in raw {
            inventory.admit(file);
        }
        inventory.read_roots();
        Ok(inventory)
    }

    fn read_roots(&mut self) {
        for file in &self.files {
            for part in file.path.as_str().split('/') {
                self.names
                    .insert(part.split('.').next().unwrap_or(part).to_owned());
            }
            let mut dir = dir_of(file.path.as_str());
            while self.dirs.insert(dir.to_owned()) && !dir.is_empty() {
                dir = dir_of(dir);
            }
        }
        let Some(table) = &self.pack.paths else {
            return;
        };
        let mut documents = Vec::new();
        for manifest in &self.manifests {
            match Document::read(&self.pack, &manifest.path, &manifest.text) {
                Some(Ok(document)) => documents.push(document),
                Some(Err(())) => self.losses.push(InputLoss::at(
                    manifest.path.clone(),
                    LossReason::ManifestError,
                )),
                None => {}
            }
        }
        // A manifest that gives a prefix and was not read: the paths below it are not known.
        let lost = self
            .losses
            .iter()
            .filter(|loss| loss.reason == LossReason::ManifestError)
            .filter_map(|loss| match &loss.scope {
                LossScope::Path(path) => Some(path),
                _ => None,
            })
            .filter(|path| {
                let name = path.as_str().rsplit('/').next().unwrap_or("");
                let mut specs = table.manifests.iter();
                specs.any(|m| m.file == name && m.prefix.is_some())
            });
        let lost = lost.map(|path| dir_of(path.as_str()).to_owned()).collect();
        self.roots = Roots::read(table, &documents, lost, |d| self.dirs.contains(d));
        self.packages = Packages::read(table, &documents);
        self.builds = self.read_builds();
    }

    /// A manifest that names a module and does not parse names none. The pack that owns the
    /// language of the manifest reports it.
    fn read_builds(&self) -> Vec<Build> {
        // The manifest of a crate is the one that names its package.
        let crates = self.pack.paths.iter().flat_map(|p| &p.manifests);
        let crate_manifest = crates
            .filter(|m| m.packages.is_some())
            .map(|m| m.file.as_str())
            .next();
        let (Some(exports), Some(crate_manifest)) = (&self.pack.exports, crate_manifest) else {
            return Vec::new();
        };
        let naming: Vec<Naming<'_>> = self
            .manifests
            .iter()
            .filter_map(|m| {
                Some(Naming {
                    path: m.path.as_str(),
                    value: self.pack.manifest(&m.path, &m.text)?.0,
                })
            })
            .collect();
        builds(exports, &naming, &self.packages, crate_manifest)
    }

    /// Say which files of the inventory are mirrors. Call it before the files are parsed.
    pub fn set_mirrors(&mut self, mirrors: &[Mirror]) {
        let all = mirrors.iter();
        let all = all.map(|m| (m.path.as_str().to_owned(), m.clone()));
        self.mirrors = all.collect();
    }

    pub(crate) fn mirrored(&self, path: &str) -> Option<&Mirror> {
        self.mirrors.get(path)
    }

    /// A file of the inventory can be a mirror.
    pub(crate) fn has_mirrors(&self) -> bool {
        !self.mirrors.is_empty()
    }

    pub(crate) fn builds(&self) -> &[Build] {
        &self.builds
    }

    /// A folder or a file of the inventory has this name.
    pub(crate) fn holds_name(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// A folder that holds a file of the inventory, below it or deeper.
    pub(crate) fn is_dir(&self, dir: &str) -> bool {
        self.dirs.contains(dir)
    }

    fn admit(&mut self, file: RawFile) {
        let Some(claim) = self.pack.claims(&file.path) else {
            return;
        };
        let sha256 = sha256_hex(&file.bytes);
        let reason = match claim {
            Claim::Source => LossReason::InvalidUtf8,
            Claim::Manifest => LossReason::ManifestError,
        };
        let Ok(text) = String::from_utf8(file.bytes) else {
            self.losses.push(InputLoss::at(file.path, reason));
            return;
        };
        match claim {
            Claim::Source => {
                let id = FileId(self.files.len() as u32);
                self.by_path.insert(file.path.as_str().to_owned(), id);
                self.files.push(SourceFile {
                    path: file.path,
                    text: text.into(),
                    sha256,
                });
            }
            Claim::Manifest => self.manifests.push(ManifestFile {
                path: file.path,
                text,
            }),
        }
    }

    pub fn pack(&self) -> &Arc<Pack> {
        &self.pack
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn ids(&self) -> impl Iterator<Item = FileId> + use<> {
        (0..self.files.len() as u32).map(FileId)
    }

    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id.index()]
    }

    /// The file at `path`, as a project path text.
    pub fn id_of(&self, path: &str) -> Option<FileId> {
        self.by_path.get(path).copied()
    }

    pub(crate) fn roots(&self) -> &Roots {
        &self.roots
    }

    pub(crate) fn packages(&self) -> &Packages {
        &self.packages
    }

    /// The input that the inventory did not take.
    pub fn losses(&self) -> &[InputLoss] {
        &self.losses
    }
}
