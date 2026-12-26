//! The Scippy library facade: one project in, one canonical fact set out.
//!
//! The command line resolves flags and environment variables and prints; the library does
//! neither. [`Scippy::open`] holds a root and its resolved configuration, and [`Scippy::index`]
//! reads, resolves, and returns the canonical [`Snapshot`]. The SCIP file is the one that the
//! command line writes.

use std::path::{Path, PathBuf};

use scippy_core::{
    AnalysisResult, IndexRequest, LanguagePack, PreparedWorkspace, RootMode, ScippyError, analyze,
    write_scip,
};
use scippy_model::Snapshot;
use scippy_notes::NotesPack;
use scippy_python::PythonScippyPack;
use scippy_rust::RustPack;

mod publish;

pub use publish::{Databases, Published, publish};
pub use scippy_model as model;
pub use scippy_store as store;

/// The configuration of one indexing request, resolved once.
#[derive(Clone, Debug)]
pub struct Config {
    pub root: PathBuf,
    pub output: PathBuf,
    pub root_mode: RootMode,
    pub package_name: Option<String>,
    pub package_version: Option<String>,
    /// The input limits that the caller fixes. Each pack has a default for the others.
    pub limits: scippy_core::LimitOverrides,
    pub jobs: usize,
}

impl Config {
    /// Defaults for a project rooted at `root`. No environment variable is read here.
    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let output = root.join("index.scip");
        Self {
            root,
            output,
            root_mode: RootMode::All,
            package_name: None,
            package_version: None,
            limits: scippy_core::LimitOverrides::default(),
            jobs: std::thread::available_parallelism().map_or(1, |n| n.get()),
        }
    }
}

/// One open project. Configuration is resolved once when the value is made.
#[derive(Clone)]
pub struct Scippy {
    config: Config,
}

impl Scippy {
    /// Open a project root with default configuration.
    pub fn open(root: impl AsRef<Path>) -> Self {
        Self {
            config: Config::for_root(root.as_ref().to_path_buf()),
        }
    }

    /// Use a configuration that the caller already resolved.
    pub fn with_config(config: Config) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The built-in packs. They are data folders plus their glue.
    pub fn packs() -> [&'static dyn LanguagePack; 3] {
        [
            &PythonScippyPack,
            &NotesPack {
                section_digests: true,
            },
            &RustPack,
        ]
    }

    fn request(&self) -> IndexRequest {
        let mut request = IndexRequest::new(self.config.root.clone(), self.config.output.clone());
        request.root_mode = self.config.root_mode;
        request.limit_overrides = Some(self.config.limits);
        request.package_name = self.config.package_name.clone();
        request.package_version = self.config.package_version.clone();
        request.jobs = self.config.jobs;
        request
    }

    /// Index the project and return the canonical fact set. Nothing is printed and no file is
    /// written.
    pub fn index(&self) -> Result<Indexed, ScippyError> {
        let request = self.request();
        let workspace = PreparedWorkspace::new(&request, &Self::packs())?;
        let result = analyze(&workspace)?;
        let snapshot = result.snapshot();
        Ok(Indexed { snapshot, result })
    }
}

/// The result of one library run.
pub struct Indexed {
    snapshot: Snapshot,
    result: AnalysisResult,
}

impl Indexed {
    /// The canonical fact set. Every projection reads this value.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// The SCIP index of the run. The first call encodes it, and each later call returns the same
    /// bytes.
    pub fn scip_bytes(&self) -> Result<&[u8], ScippyError> {
        self.result.scip_bytes()
    }

    /// Write the SCIP bytes to `path` through an atomic rename.
    pub fn write_scip(&self, path: impl AsRef<Path>) -> Result<(), ScippyError> {
        write_scip(path.as_ref(), self.scip_bytes()?)
    }

    pub fn report(&self) -> &scippy_core::IndexReport {
        self.result.report()
    }

    pub fn result(&self) -> &AnalysisResult {
        &self.result
    }

    pub fn input_complete(&self) -> bool {
        self.result.input_complete()
    }

    pub fn analysis_exact(&self) -> bool {
        self.result.analysis_exact()
    }
}

/// Open a project root and index it with its configuration resolved once.
pub fn index(root: impl AsRef<Path>) -> Result<Indexed, ScippyError> {
    Scippy::open(root).index()
}
