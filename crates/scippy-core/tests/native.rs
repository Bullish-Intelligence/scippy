//! The native engine seam, with a fake pack.
//!
//! The pack treats each line `ref <name>` of a `.txt` file as a reference to the document
//! `<name>.txt`, and each line `tag <name>` as a reference to a virtual symbol.
//! A line `ref <name>` that names a file that is not `.txt` makes a stub document.

use std::path::Path;

use protobuf::Message;
use scip::types::{Index, SymbolRole};
use scippy_core::{
    DeclKind, Descriptor, Engine, ExternalIdentity, Identity, IndexReport, IndexRequest,
    LanguagePack, Manifest, MultiTargetStats, NativeAnalysis, NativeDeclaration, NativeDocument,
    NativeInput, NativeOutput, NativeReference, NativeTarget, Package, PrepareError, PreparedPack,
    PreparedWorkspace, ProjectModel, ProjectRelativePath, Reach, ReferenceKind, ReferenceRole,
    RootMode, ScippyError, Scope, SymbolKind, VirtualSymbol, analyze, write_scip,
};

/// Analyze, encode, and write the SCIP file: what a publication does without a database.
fn index_to_file(
    request: &IndexRequest,
    packs: &[&dyn LanguagePack],
) -> Result<IndexReport, ScippyError> {
    let result = PreparedWorkspace::new(request, packs).and_then(|w| analyze(&w))?;
    result.write_trace()?;
    write_scip(&request.output, &result.encode_scip()?)?;
    Ok(result.into_report())
}

struct Fake;

struct Model;

impl ProjectModel for Model {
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
    /// The pack refuses a declaration named `secret` as the target of any reference.
    fn accepts_target(&self, _: ReferenceKind, _: &[Scope], _: &[Scope], d: &Scope) -> bool {
        d.name != "secret"
    }
}

impl LanguagePack for Fake {
    fn id(&self) -> &'static str {
        "fake"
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
    fn prepare(&self, _: &Path, _: RootMode) -> Result<Box<dyn PreparedPack>, PrepareError> {
        Ok(Box::new(FakePrepared))
    }
}

struct FakePrepared;

impl PreparedPack for FakePrepared {
    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        let mut out = NativeOutput::default();
        let mut stubs = Vec::new();
        for source in input.sources {
            let mut references = Vec::new();
            let mut declarations = Vec::new();
            // The span of each declaration of the document, by name, for the lines that name one.
            let mut spans: Vec<(&str, (u32, u32))> = Vec::new();
            let mut at = 0u32;
            for line in source.text.lines() {
                let len = line.len() as u32;
                if let Some(name) = line.strip_prefix("decl ") {
                    spans.push((name, (at, at + len)));
                }
                at += len + 1;
            }
            let span_of = |name: &str| spans.iter().find(|(n, _)| *n == name).map(|(_, s)| *s);
            let mut at = 0u32;
            for line in source.text.lines() {
                let len = line.len() as u32;
                let span = (at, at + len);
                at += len + 1;
                let mut parts = line.split(' ');
                match (parts.next(), parts.next()) {
                    // `local <name>`: a reference to a declaration of the same document.
                    (Some("local"), Some(name)) => references.push(NativeReference {
                        span,
                        role: ReferenceRole::Reference,
                        targets: span_of(name)
                            .map(|s| vec![NativeTarget::Declaration(source.path.clone(), s)])
                            .unwrap_or_default(),
                        reason: None,
                        kind: None,
                        supertype: None,
                        union: false,
                    }),
                    // `skip <name>`: the pack skipped the target file. It gives no target.
                    (Some("skip"), Some(_)) => references.push(NativeReference {
                        span,
                        role: ReferenceRole::Reference,
                        targets: Vec::new(),
                        reason: Some("target-skipped"),
                        kind: None,
                        supertype: None,
                        union: false,
                    }),
                    // `lost <name>`: a target span that no declaration claims.
                    (Some("lost"), Some(_)) => references.push(NativeReference {
                        span,
                        role: ReferenceRole::Reference,
                        targets: vec![NativeTarget::Declaration(source.path.clone(), (500, 501))],
                        reason: None,
                        kind: None,
                        supertype: None,
                        union: false,
                    }),
                    // `both <name>`: two targets, a declaration and a file.
                    (Some("both"), Some(name)) => references.push(NativeReference {
                        span,
                        role: ReferenceRole::Reference,
                        targets: span_of(name)
                            .into_iter()
                            .map(|s| NativeTarget::Declaration(source.path.clone(), s))
                            .chain([NativeTarget::Declaration(
                                ProjectRelativePath::new("b.txt").unwrap(),
                                (0, 0),
                            )])
                            .collect(),
                        reason: None,
                        kind: None,
                        supertype: None,
                        union: false,
                    }),
                    // `deny <name>`: a reference to the declaration `secret` of `b.txt`, which the pack refuses.
                    (Some("deny"), Some(_)) => references.push(NativeReference {
                        span,
                        role: ReferenceRole::Reference,
                        targets: vec![NativeTarget::Declaration(
                            ProjectRelativePath::new("b.txt").unwrap(),
                            (0, 11),
                        )],
                        reason: None,
                        kind: None,
                        supertype: None,
                        union: false,
                    }),
                    (Some("decl"), Some(name)) => declarations.push(NativeDeclaration {
                        local: None,
                        span,
                        name: name.to_string(),
                        kind: DeclKind::Section,
                        of_module: false,
                        whole: None,
                        digests: None,
                        outline: None,
                        extent: None,
                        body: None,
                    }),
                    (Some("ref"), Some(name)) => {
                        let file = input
                            .files
                            .iter()
                            .find(|f| f.path.as_str().starts_with(name));
                        let targets = file
                            .map(|f| {
                                if !f.path.as_str().ends_with(".txt") {
                                    stubs.push(f.path.clone());
                                }
                                vec![NativeTarget::Declaration(f.path.clone(), (0, 0))]
                            })
                            .unwrap_or_default();
                        references.push(NativeReference {
                            span,
                            role: if name.starts_with("read") {
                                ReferenceRole::Read
                            } else {
                                ReferenceRole::Reference
                            },
                            targets,
                            reason: None,
                            kind: None,
                            supertype: None,
                            union: false,
                        });
                    }
                    (Some("tag"), Some(name)) => {
                        out.virtual_symbols.push(VirtualSymbol {
                            key: name.to_string(),
                            identity: ExternalIdentity {
                                package: Package {
                                    manager: "fake".into(),
                                    name: "tags".into(),
                                    version: String::new(),
                                },
                                descriptors: vec![Descriptor::Namespace(name.to_string())],
                                kind: SymbolKind::Key,
                                display_name: name.to_string(),
                            },
                        });
                        references.push(NativeReference {
                            span,
                            role: ReferenceRole::Reference,
                            targets: vec![NativeTarget::Virtual(name.to_string())],
                            reason: None,
                            kind: None,
                            supertype: None,
                            union: false,
                        });
                    }
                    _ => {}
                }
            }
            out.documents.push(NativeDocument {
                named_scopes: Vec::new(),
                path: source.path.clone(),
                stub: false,
                module: true,
                outline: None,
                declarations,
                scopes: Vec::new(),
                references,
            });
        }
        for path in stubs {
            out.documents.push(NativeDocument {
                named_scopes: Vec::new(),
                path,
                stub: true,
                module: true,
                outline: None,
                declarations: Vec::new(),
                scopes: Vec::new(),
                references: Vec::new(),
            });
        }
        out
    }
}

impl NativeAnalysis for Fake {
    fn default_package(&self) -> Package {
        Package {
            manager: "fake".into(),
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

fn index(dir: &Path) -> Index {
    let out = dir.join("out.scip");
    let report = index_to_file(&IndexRequest::new(dir, &out), &[&Fake]).unwrap();
    assert_eq!(report.references_unresolved, 1);
    Index::parse_from_bytes(&std::fs::read(&out).unwrap()).unwrap()
}

#[test]
fn a_native_pack_declares_resolves_and_gets_external_and_stub_symbols() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("a.txt"),
        "decl head\nref b\ntag urgent\nref missing\nref readme.png\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("b.txt"), "decl other\n").unwrap();
    std::fs::write(dir.path().join("readme.png"), "").unwrap();
    let index = index(dir.path());
    let doc = |p: &str| {
        index
            .documents
            .iter()
            .find(|d| d.relative_path == p)
            .unwrap()
    };
    let a = doc("a.txt");
    // The definitions: the module and one heading. Then three references that resolve.
    let defs: Vec<_> = a
        .occurrences
        .iter()
        .filter(|o| o.symbol_roles & SymbolRole::Definition as i32 != 0)
        .collect();
    assert_eq!(defs.len(), 2);
    let refs: Vec<_> = a
        .occurrences
        .iter()
        .filter(|o| o.symbol_roles & SymbolRole::Definition as i32 == 0)
        .collect();
    assert_eq!(refs.len(), 3);
    assert!(refs.iter().any(|o| o.symbol.ends_with("`b.txt`/")));
    assert!(refs.iter().any(|o| o.symbol.ends_with("urgent/")));
    assert!(
        refs.iter()
            .any(|o| o.symbol_roles & SymbolRole::ReadAccess as i32 != 0)
    );
    // The tag is an external symbol, and the stub defines the file.
    assert_eq!(index.external_symbols.len(), 1);
    let stub = doc("readme.png");
    assert_eq!(stub.language, "");
    assert_eq!(stub.occurrences.len(), 1);
}

/// The sorted trace lines of a native run, and its report.
fn traced(dir: &Path) -> (IndexReport, Vec<String>) {
    let mut request = IndexRequest::new(dir, dir.join("out.scip"));
    request.trace = Some(dir.join("trace.txt"));
    let report = index_to_file(&request, &[&Fake]).unwrap();
    let trace = std::fs::read_to_string(dir.join("trace.txt")).unwrap();
    (report, trace.lines().map(str::to_owned).collect())
}

/// The native reference outcomes, the report counters, and the trace lines.
///
/// The references are: an exact local target, a file target, a virtual target, a skipped target,
/// an unresolved reference, a target that joins no declaration, a refused declaration, and a
/// reference with two targets.
///
/// A native reference has no raw ends. It adds no multi-target statistic and no unjoined end. Its
/// trace line has no `ends`, `shadowed`, or `unjoined` field. This is the D11 change of step M.
#[test]
fn native_outcomes_counters_and_trace_lines_are_pinned() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("a.txt"),
        "decl head\nlocal head\nref b\ntag urgent\nskip gone\nref missing\nlost x\ndeny x\nboth head\n",
    )
    .unwrap();
    // `deny` targets the declaration `secret`, at the span (0, 11).
    std::fs::write(dir.path().join("b.txt"), "decl secret\n").unwrap();
    let (report, trace) = traced(dir.path());
    // An exact local target, a file target, and a virtual target resolve.
    assert_eq!(report.references_resolved, 3);
    assert_eq!(report.references_external, 1);
    assert_eq!(report.references_ambiguous, 1);
    // A skipped target, an unresolved reference, a lost target, and a refused target.
    assert_eq!(report.references_unresolved, 4);
    let reasons: Vec<_> = report.unresolved_reasons.iter().collect();
    assert_eq!(
        reasons,
        [
            (&"no-declaration", &1),
            (&"no-path", &1),
            (&"not-targetable", &1),
            (&"target-skipped", &1),
        ]
    );
    // D11: a native reference counts no multi-target statistic and no unjoined end.
    assert_eq!(report.multi_target, MultiTargetStats::default());
    assert!(report.unjoined_end_kinds.is_empty());
    // Before step M each line ended `ends=N shadowed=0 joined=J unjoined=[..] targets=[..]`.
    let head = "scippy fake p . `a.txt`/head.";
    let file_b = "scippy fake p . `b.txt`/";
    assert_eq!(
        trace,
        [
            format!("a.txt:2:0\tresolved\t{head}\tjoined=1 targets=[a.txt:0]"),
            format!("a.txt:3:0\tresolved\t{file_b}\tjoined=1 targets=[b.txt:0]"),
            "a.txt:4:0\tresolved\tscippy fake tags . urgent/\tjoined=0 targets=[~<virtual>:0]"
                .to_owned(),
            "a.txt:5:0\tunresolved\ttarget-skipped\tjoined=0 targets=[]".to_owned(),
            "a.txt:6:0\tunresolved\tno-path\tjoined=0 targets=[]".to_owned(),
            "a.txt:7:0\tunresolved\tno-declaration\tjoined=0 targets=[]".to_owned(),
            "a.txt:8:0\tunresolved\tnot-targetable\tjoined=0 targets=[]".to_owned(),
            format!("a.txt:9:0\tambiguous\t{head} | {file_b}\tjoined=2 targets=[a.txt:0,b.txt:0]"),
        ]
    );
}
