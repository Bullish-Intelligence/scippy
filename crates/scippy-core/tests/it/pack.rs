//! A small language pack for the tests of the run.
//!
//! It reads `.txt` files. Each line is one statement:
//! - `decl NAME` declares a key;
//! - `local NAME...` names keys of the same file;
//! - `ref FILE...` names the files `FILE.txt`;
//! - `tag NAME` names an outside symbol;
//! - `skip NAME` names nothing, with a reason of the pack;
//! - `lose` makes the pack leave the file out.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use scippy_core::{
    AnalysisResult, DeclKind, Descriptor, Diagnostic, Identity, IndexRequest, InputLimits,
    InputProblem, LanguagePack, LossReason, Manifest, OutsideIdentity, PackDeclaration,
    PackDocument, PackInput, PackOutput, PackReference, PackTarget, Package, PrepareError,
    PreparedPack, PreparedWorkspace, ProjectModel, ProjectRelativePath, Reach, Scope, Severity,
    Stage, SymbolKind, analyze,
};

/// What the pack does beside its analysis.
#[derive(Clone, Default)]
pub struct Settings {
    /// The preparation fails.
    pub fail: bool,
    /// The input limits that the prepared pack suggests.
    pub limits: Option<InputLimits>,
    pub diagnostic: Option<Diagnostic>,
    pub problem: Option<InputProblem>,
    /// The analysis writes this file.
    pub writes: Option<std::path::PathBuf>,
}

#[derive(Default)]
pub struct LinePack {
    pub settings: Settings,
    pub prepared: AtomicUsize,
    /// The path and the text of each source and of each manifest that the pack got.
    pub seen: std::sync::Arc<Mutex<Vec<(String, String)>>>,
}

impl LinePack {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    pub fn times_prepared(&self) -> usize {
        self.prepared.load(Ordering::SeqCst)
    }

    /// Analyze the project of the request.
    pub fn analyze(&self, request: &IndexRequest) -> AnalysisResult {
        PreparedWorkspace::new(request, &[self])
            .and_then(|workspace| analyze(&workspace))
            .unwrap()
    }
}

/// A folder with these files, and a request for it. The output lies in the folder `out`.
pub fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, IndexRequest) {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let request = IndexRequest::new(dir.path(), dir.path().join("out").join("index.scip"));
    (dir, request)
}

fn package(name: &str) -> Package {
    Package {
        manager: "lines".into(),
        name: name.into(),
        version: String::new(),
    }
}

struct Model;

fn identity(path: &ProjectRelativePath, name: Option<&str>) -> Identity {
    let mut descriptors = vec![Descriptor::Namespace(path.as_str().to_owned())];
    descriptors.extend(name.map(|n| Descriptor::Term(n.to_owned())));
    Identity {
        reach: Reach::Global,
        descriptors,
        kind: name.map_or(SymbolKind::File, |_| SymbolKind::Key),
        display_name: name.unwrap_or(path.as_str()).to_owned(),
    }
}

impl ProjectModel for Model {
    fn package(&self) -> Package {
        package("p")
    }
    fn module_identity(&self, document: &PackDocument) -> Option<Identity> {
        Some(identity(&document.path, None))
    }
    fn identity(
        &self,
        document: &PackDocument,
        _: &[Scope],
        declaration: &Scope,
        _: &[Scope],
    ) -> Identity {
        identity(&document.path, Some(&declaration.name))
    }
}

impl LanguagePack for LinePack {
    fn id(&self) -> &'static str {
        "lines"
    }
    fn scip_language(&self) -> &'static str {
        "Text"
    }
    fn accepts(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "txt")
    }
    fn prepare(&self, _: &toml::Table) -> Result<Box<dyn PreparedPack>, PrepareError> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        if self.settings.fail {
            return Err(PrepareError {
                pack: "lines".to_owned(),
                message: "the settings are malformed".to_string(),
            });
        }
        Ok(Box::new(Prepared {
            settings: self.settings.clone(),
            seen: self.seen.clone(),
        }))
    }
}

struct Prepared {
    settings: Settings,
    seen: std::sync::Arc<Mutex<Vec<(String, String)>>>,
}

impl PreparedPack for Prepared {
    fn input_limits(&self) -> Option<InputLimits> {
        self.settings.limits
    }
    fn root_manifest(&self) -> Option<&'static str> {
        Some("lines.toml")
    }
    fn project_model(
        &self,
        _: &[ProjectRelativePath],
        manifests: &[Manifest],
        _: &mut dyn FnMut(InputProblem),
    ) -> Box<dyn ProjectModel> {
        let seen = manifests
            .iter()
            .map(|m| (m.path.as_str().to_owned(), m.text.clone()));
        self.seen.lock().unwrap().extend(seen);
        Box::new(Model)
    }
    fn analyze(&self, input: &PackInput) -> PackOutput {
        if let Some(path) = &self.settings.writes {
            std::fs::write(path, "changed after the read\n").unwrap();
        }
        let mut out = PackOutput::default();
        for source in input.sources {
            let seen = (source.path.as_str().to_owned(), source.text.to_string());
            self.seen.lock().unwrap().push(seen);
            if source.text.starts_with("lose") {
                out.lose(InputProblem::at(
                    Severity::Error,
                    Stage::Parse,
                    LossReason::SyntaxError,
                    source.path.as_str(),
                    "the pack cannot read this file".to_string(),
                ));
                continue;
            }
            let file = |name: &str| {
                let path = format!("{name}.txt");
                input.sources.iter().position(|s| s.path.as_str() == path)
            };
            let document = document(source, out.documents.len(), &file, &mut out.outside);
            out.documents.push(document);
        }
        out.diagnostics.extend(self.settings.diagnostic.clone());
        if let Some(problem) = self.settings.problem.clone() {
            out.lose(problem);
        }
        out
    }
}

fn document(
    source: &scippy_core::SourceText,
    at: usize,
    file: &dyn Fn(&str) -> Option<usize>,
    outside: &mut Vec<OutsideIdentity>,
) -> PackDocument {
    let mut document = PackDocument::new(source.path.clone());
    let keys: Vec<&str> = source
        .text
        .lines()
        .filter_map(|l| l.strip_prefix("decl "))
        .collect();
    let mut start = 0;
    for line in source.text.lines() {
        let span = (start, start + line.len() as u32);
        start = span.1 + 1;
        let (statement, rest) = line.split_once(' ').unwrap_or((line, ""));
        let names = rest.split(' ');
        let mut reason = None;
        let targets: Vec<PackTarget> = match statement {
            "decl" => {
                let declaration = PackDeclaration::new(DeclKind::Section, rest, span);
                document.declarations.push(declaration);
                continue;
            }
            "local" => names
                .filter_map(|name| keys.iter().position(|k| *k == name))
                .map(|declaration| PackTarget::Declaration {
                    document: at,
                    declaration,
                })
                .collect(),
            "ref" => names.filter_map(file).map(PackTarget::Module).collect(),
            "tag" => {
                outside.push(OutsideIdentity {
                    package: package("tags"),
                    descriptors: vec![Descriptor::Namespace(rest.to_owned())],
                    kind: SymbolKind::Key,
                    display_name: rest.to_owned(),
                });
                vec![PackTarget::Outside(outside.len() - 1)]
            }
            "skip" => {
                reason = Some("target-skipped");
                Vec::new()
            }
            _ => continue,
        };
        document.references.push(PackReference {
            reason,
            ..PackReference::new(span, targets)
        });
    }
    document
}
