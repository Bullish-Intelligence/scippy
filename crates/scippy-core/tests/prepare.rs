//! Pack preparation and the explicit record of lost input.
//!
//! The core prepares every enabled pack before discovery, also a pack that finds no file. A
//! malformed required configuration fails the run, whatever files the project holds. A pack that
//! is not enabled is never prepared. An error diagnostic that no producer explained still makes
//! the input incomplete, through a loss with no path.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use scippy_core::{
    DeclKind, Descriptor, Diagnostic, Engine, Identity, IndexReport, IndexRequest, InputLimits,
    InputLoss, InputProblem, LanguagePack, LimitOverrides, LossReason, LossScope, Manifest,
    NativeAnalysis, NativeDeclaration, NativeDocument, NativeInput, NativeOutput, Package,
    PrepareError, PreparedPack, PreparedWorkspace, ProjectModel, ProjectRelativePath, Reach,
    RootMode, ScippyError, Scope, Severity, Stage, SymbolKind, analyze, write_scip,
};

/// Analyze, encode, and write the SCIP file: what a publication does without a database.
fn index_to_file(
    request: &IndexRequest,
    packs: &[&dyn LanguagePack],
) -> Result<IndexReport, ScippyError> {
    let result = PreparedWorkspace::new(request, packs).and_then(|w| analyze(&w, None))?;
    write_scip(&request.output, &result.encode_scip()?)?;
    Ok(result.into_report())
}

/// A native pack. Its preparation fails when `fail` is set. Its analysis reports what `report`
/// holds: a diagnostic and the losses.
struct Probe {
    enabled: bool,
    fail: bool,
    prepared: Arc<AtomicUsize>,
    diagnostic: Option<Diagnostic>,
    problem: Option<InputProblem>,
    /// The input limits that the prepared pack suggests.
    limits: Option<InputLimits>,
}

impl Probe {
    fn new() -> Self {
        Self {
            enabled: true,
            fail: false,
            prepared: Arc::default(),
            diagnostic: None,
            problem: None,
            limits: None,
        }
    }
}

struct Model;

impl ProjectModel for Model {
    fn resolver_globals(&self, _: &ProjectRelativePath) -> Vec<(String, String)> {
        Vec::new()
    }
    fn module_identity(&self, path: &ProjectRelativePath) -> Option<Identity> {
        Some(Identity {
            reach: Reach::Global,
            descriptors: vec![Descriptor::Namespace(path.as_str().to_string())],
            kind: SymbolKind::File,
            display_name: path.as_str().to_string(),
        })
    }
    fn identity(
        &self,
        path: &ProjectRelativePath,
        _: &[Scope],
        d: &Scope,
        _: &[Scope],
    ) -> Identity {
        Identity {
            reach: Reach::Global,
            descriptors: vec![
                Descriptor::Namespace(path.as_str().to_string()),
                Descriptor::Term(d.name.clone()),
            ],
            kind: SymbolKind::Key,
            display_name: d.name.clone(),
        }
    }
}

impl LanguagePack for Probe {
    fn id(&self) -> &'static str {
        "probe"
    }
    fn scip_language(&self) -> &'static str {
        "Text"
    }
    fn accepts(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "txt")
    }
    fn engine(&self) -> Option<Engine<'_>> {
        Some(Engine::Native(self))
    }
    fn enabled(&self, _: &Path) -> bool {
        self.enabled
    }
    fn prepare(&self, _: &Path, _: RootMode) -> Result<Box<dyn PreparedPack>, PrepareError> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(PrepareError {
                pack: "probe",
                message: "the settings are malformed".to_string(),
            });
        }
        Ok(Box::new(Prepared {
            diagnostic: self.diagnostic.clone(),
            problem: self.problem.clone(),
            limits: self.limits,
        }))
    }
}

impl NativeAnalysis for Probe {
    fn default_package(&self) -> Package {
        Package {
            manager: "probe".into(),
            name: "p".into(),
            version: String::new(),
        }
    }
    fn project_model(
        &self,
        _: &Path,
        _: &[ProjectRelativePath],
        _: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        Box::new(Model)
    }
}

struct Prepared {
    diagnostic: Option<Diagnostic>,
    problem: Option<InputProblem>,
    limits: Option<InputLimits>,
}

impl PreparedPack for Prepared {
    fn input_limits(&self) -> Option<InputLimits> {
        self.limits
    }

    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        let mut out = NativeOutput::default();
        for source in input.sources {
            out.documents.push(NativeDocument {
                path: source.path.clone(),
                stub: false,
                module: true,
                outline: None,
                declarations: vec![NativeDeclaration {
                    span: (0, 4),
                    name: "head".into(),
                    kind: DeclKind::Section,
                    of_module: false,
                    whole: None,
                    digests: None,
                    outline: None,
                    extent: None,
                    body: None,
                }],
                scopes: Vec::new(),
                references: Vec::new(),
            });
        }
        out.diagnostics.extend(self.diagnostic.clone());
        if let Some(problem) = self.problem.clone() {
            out.lose(problem);
        }
        out
    }
}

fn error(code: &'static str, file: Option<&str>) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        stage: Stage::Discover,
        file: file.map(str::to_owned),
        range: None,
        code,
        message: "the probe reports an error".to_string(),
    }
}

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

fn index_error(pack: &Probe, dir: &Path) -> (String, bool) {
    let out = dir.join("out").join("index.scip");
    let result = index_to_file(&IndexRequest::new(dir, &out), &[pack]);
    let Err(ScippyError::Prepare(error)) = result else {
        panic!("expected a preparation error: {:?}", result.map(|_| ()));
    };
    (error.to_string(), out.exists())
}

#[test]
fn a_failed_preparation_gives_one_error_for_every_set_of_files() {
    let pack = Probe {
        fail: true,
        ..Probe::new()
    };
    // No file, a file that no pack accepts, and a file that the pack accepts.
    let none = project(&[]);
    let other = project(&[("private.py", "x = 1\n")]);
    let own = project(&[("private.py", "x = 1\n"), ("n.txt", "head\n")]);
    let errors: Vec<(String, bool)> = [&none, &other, &own]
        .iter()
        .map(|d| index_error(&pack, d.path()))
        .collect();
    assert!(
        errors[0].0.contains("the settings are malformed"),
        "{errors:?}"
    );
    assert_eq!(errors[0], errors[1]);
    assert_eq!(errors[1], errors[2]);
    // The run wrote no file.
    assert!(!errors[2].1);
    assert_eq!(pack.prepared.load(Ordering::SeqCst), 3);
}

#[test]
fn a_disabled_pack_is_never_prepared() {
    let pack = Probe {
        enabled: false,
        fail: true,
        ..Probe::new()
    };
    let dir = project(&[("n.txt", "head\n")]);
    let out = dir.path().join("index.scip");
    index_to_file(&IndexRequest::new(dir.path(), &out), &[&pack]).unwrap();
    assert_eq!(pack.prepared.load(Ordering::SeqCst), 0);
}

#[test]
fn a_run_prepares_each_enabled_pack_once() {
    let pack = Probe::new();
    let dir = project(&[("a.txt", "head\n"), ("b.txt", "head\n")]);
    let out = dir.path().join("index.scip");
    index_to_file(&IndexRequest::new(dir.path(), &out), &[&pack]).unwrap();
    assert_eq!(pack.prepared.load(Ordering::SeqCst), 1);
}

fn snapshot_of(pack: &Probe) -> scippy_core::AnalysisResult {
    let dir = project(&[("n.txt", "head\n")]);
    let out = dir.path().join("index.scip");
    PreparedWorkspace::new(&IndexRequest::new(dir.path(), &out), &[pack])
        .and_then(|workspace| analyze(&workspace, None))
        .unwrap()
}

#[test]
fn an_error_with_no_producer_record_still_makes_the_input_incomplete() {
    let pack = Probe {
        diagnostic: Some(error("probe-failure", None)),
        ..Probe::new()
    };
    let snapshot = snapshot_of(&pack);
    assert!(!snapshot.input_complete());
    assert_eq!(
        snapshot.lost_input(),
        [InputLoss::run(LossReason::UnclassifiedError)]
    );
}

#[test]
fn a_producer_record_explains_its_error() {
    // One constructor makes the record and the diagnostic: they name the same path and code.
    let pack = Probe {
        problem: Some(InputProblem::at(
            Severity::Error,
            Stage::Discover,
            LossReason::SupportFileError,
            "n.txt",
            "the probe reports an error".to_string(),
        )),
        ..Probe::new()
    };
    let snapshot = snapshot_of(&pack);
    assert!(!snapshot.input_complete());
    assert_eq!(snapshot.lost_input().len(), 1);
    assert_eq!(
        snapshot.lost_input()[0].reason,
        LossReason::SupportFileError
    );
    assert_eq!(snapshot.diagnostics()[0].code, "support-file-error");
    assert!(matches!(snapshot.lost_input()[0].scope, LossScope::Path(_)));
}

#[test]
fn a_run_without_a_loss_is_complete() {
    let snapshot = snapshot_of(&Probe::new());
    assert!(snapshot.input_complete());
    assert!(snapshot.lost_input().is_empty());
}

// ---- the input limits come from the one preparation of the run ----

fn files_over_the_limit(request: &IndexRequest, pack: &Probe) -> (usize, usize) {
    let result = PreparedWorkspace::new(request, &[pack])
        .and_then(|w| analyze(&w, None))
        .unwrap();
    (result.documents().len(), result.lost_files().len())
}

#[test]
fn the_run_prepares_each_pack_once_and_takes_the_limits_of_the_pack() {
    let dir = project(&[
        ("small.txt", "head\n"),
        ("big.txt", "head and a long tail\n"),
    ]);
    let pack = Probe {
        limits: Some(InputLimits {
            max_file_bytes: 8,
            max_total_bytes: 1000,
        }),
        ..Probe::new()
    };
    let mut request = IndexRequest::new(dir.path(), dir.path().join("out").join("index.scip"));
    request.limit_overrides = Some(LimitOverrides::default());
    // The pack allows 8 bytes: the big file is lost, the small file is indexed.
    assert_eq!(files_over_the_limit(&request, &pack), (1, 1));
    assert_eq!(pack.prepared.load(Ordering::SeqCst), 1);
}

#[test]
fn a_limit_that_the_caller_fixes_wins_over_the_limit_of_the_pack() {
    let dir = project(&[
        ("small.txt", "head\n"),
        ("big.txt", "head and a long tail\n"),
    ]);
    let pack = Probe {
        limits: Some(InputLimits {
            max_file_bytes: 8,
            max_total_bytes: 1000,
        }),
        ..Probe::new()
    };
    let mut request = IndexRequest::new(dir.path(), dir.path().join("out").join("index.scip"));
    request.limit_overrides = Some(LimitOverrides {
        max_file_bytes: Some(100),
        max_total_bytes: None,
    });
    assert_eq!(files_over_the_limit(&request, &pack), (2, 0));
    // The caller fixes the total limit too: 22 bytes hold the big file (21 bytes) and no more.
    request.limit_overrides = Some(LimitOverrides {
        max_file_bytes: Some(100),
        max_total_bytes: Some(22),
    });
    assert_eq!(files_over_the_limit(&request, &pack), (1, 1));
    assert_eq!(pack.prepared.load(Ordering::SeqCst), 2);
}

#[test]
fn a_pack_with_no_limits_leaves_the_default_and_no_overrides_leave_the_request() {
    let dir = project(&[
        ("small.txt", "head\n"),
        ("big.txt", "head and a long tail\n"),
    ]);
    let pack = Probe::new();
    let mut request = IndexRequest::new(dir.path(), dir.path().join("out").join("index.scip"));
    request.limit_overrides = Some(LimitOverrides::default());
    assert_eq!(files_over_the_limit(&request, &pack), (2, 0));
    // With no overrides the run uses `request.limits`, as before.
    request.limit_overrides = None;
    request.limits.max_file_bytes = 8;
    let pack = Probe {
        limits: Some(InputLimits {
            max_file_bytes: 1000,
            max_total_bytes: 1000,
        }),
        ..Probe::new()
    };
    assert_eq!(files_over_the_limit(&request, &pack), (1, 1));
}
