//! The Scippy library facade: one project in, one canonical fact set out.
//!
//! The command line resolves flags and environment variables and prints; the library does
//! neither. [`Scippy::open`] holds a root and its resolved configuration, and [`Scippy::index`]
//! reads, resolves, and returns the canonical [`Snapshot`] beside its SCIP projection.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use scippy_core::{
    AnalysisResult, IndexRequest, LanguagePack, PreparedWorkspace, RootMode, ScippyError, analyze,
};
use scippy_model::Snapshot;
use scippy_notes::NotesPack;
use scippy_python::PythonScippyPack;
use scippy_rust::RustPack;
use scippy_scip::{NameHook, SymbolTable};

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
    pub symbol_table: SymbolTable,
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
            symbol_table: SymbolTable::default(),
        }
    }
}

/// One open project. Configuration is resolved once when the value is made.
#[derive(Clone)]
pub struct Scippy {
    config: Config,
    #[allow(dead_code)]
    name_hook: Option<&'static dyn NameHook>,
}

impl Scippy {
    /// Open a project root with default configuration.
    pub fn open(root: impl AsRef<Path>) -> Self {
        Self {
            config: Config::for_root(root.as_ref().to_path_buf()),
            name_hook: None,
        }
    }

    /// Use a configuration that the caller already resolved.
    pub fn with_config(config: Config) -> Self {
        Self {
            config,
            name_hook: None,
        }
    }

    /// Install the pack's `name` hook for symbol naming.
    pub fn with_name_hook(mut self, hook: &'static dyn NameHook) -> Self {
        self.name_hook = Some(hook);
        self
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The built-in packs. They are data folders plus their glue.
    pub fn packs() -> [&'static dyn LanguagePack; 3] {
        [&PythonScippyPack, &NotesPack, &RustPack]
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

    /// Index the project, returning the canonical fact set and its projections. Nothing is
    /// printed and no file is written.
    pub fn index(&self) -> Result<Indexed, ScippyError> {
        let request = self.request();
        let workspace = PreparedWorkspace::new(&request, &Self::packs())?;
        let result = analyze(&workspace)?;
        let snapshot = result.snapshot();
        let scip =
            scippy_scip::encode_snapshot(&snapshot, &self.config.symbol_table, self.name_hook)
                .map_err(ScippyError::from)?;
        Ok(Indexed {
            snapshot,
            result,
            scip: Some(scip),
            cache: OnceLock::new(),
        })
    }
}

/// The result of one library run.
pub struct Indexed {
    snapshot: Snapshot,
    result: AnalysisResult,
    scip: Option<Vec<u8>>,
    cache: OnceLock<Vec<u8>>,
}

impl Indexed {
    /// The canonical fact set. Every projection reads this value.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// The SCIP bytes of the canonical fact set.
    pub fn scip_bytes(&self) -> &[u8] {
        if let Some(bytes) = &self.scip {
            return bytes;
        }
        self.cache.get_or_init(|| {
            scippy_scip::encode_snapshot(&self.snapshot, &SymbolTable::default(), None)
                .unwrap_or_default()
        })
    }

    /// Write the SCIP bytes to `path` through an atomic rename.
    pub fn write_scip(&self, path: impl AsRef<Path>) -> Result<(), ScippyError> {
        scippy_scip::write_scip(path.as_ref(), self.scip_bytes()).map_err(ScippyError::from)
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
