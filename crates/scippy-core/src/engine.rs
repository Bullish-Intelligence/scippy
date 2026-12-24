//! The adapter from the Scippy engine to the native contract.
//!
//! [`analyze_with_engine`] gives the engine the text that the core read, and it turns the linked
//! facts into a [`NativeOutput`]. It reads no file and holds no language name: the pack of the
//! language gives the engine pack and an [`EngineLanguage`].
//!
//! The engine decides each outcome, and the adapter only translates it:
//!
//! | Outcome | Targets of the native reference |
//! |---|---|
//! | one entity | the name span of each of its sites |
//! | ambiguous | the name spans of the sites of every candidate |
//! | module | the span `(0, 0)` of its document |
//! | builtin | the virtual symbol of the name |
//! | unresolved | none, and the reason of the engine |
//!
//! The adapter drops no input. A loss of the engine goes through [`NativeOutput::lose`].

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use scippy_engine::{DefId, FileId, Inventory, LinkedFacts, Outcome, Pack, RawFile, Span, Target};
use scippy_model::{
    DeclKind, Diagnostic, InputProblem, LossReason, LossScope, ProjectRelativePath, Role, Severity,
    Stage,
};

use crate::extract::BodyDigests;
use crate::language::{
    ExternalIdentity, NativeDeclaration, NativeDocument, NativeInput, NativeOutput,
    NativeReference, NativeSupertype, NativeTarget, REPAIRED_SYNTAX, ReferenceRole, VirtualSymbol,
    keeps_layout,
};

/// What the adapter needs from a language, besides its engine pack.
pub trait EngineLanguage: Send + Sync {
    /// Repair source text that the grammar rejects but the language accepts, as
    /// [`Analysis::repair_syntax`](crate::Analysis::repair_syntax) does.
    fn repair_syntax(&self, source: &str) -> Option<String>;
    /// The identity of the symbol of a name that the pack lists as built in, with what it is.
    fn builtin_identity(&self, name: &str, kind: DeclKind) -> ExternalIdentity;
}

/// Index the sources and the manifests of `input` with the engine.
///
/// A file with a syntax error first gets the repair of the language. If it still fails, its facts
/// stay and the loss is reported. If the engine cannot run, every source is lost.
pub fn analyze_with_engine(
    pack: &Arc<Pack>,
    language: &dyn EngineLanguage,
    input: &NativeInput,
) -> NativeOutput {
    run(pack, language, input).unwrap_or_else(|message| {
        let mut output = NativeOutput::default();
        for source in input.sources {
            output.lose(InputProblem::at(
                Severity::Warning,
                Stage::Parse,
                LossReason::BindError,
                source.path.as_str(),
                format!("skipped: {message}"),
            ));
        }
        output
    })
}

fn run(
    pack: &Arc<Pack>,
    language: &dyn EngineLanguage,
    input: &NativeInput,
) -> Result<NativeOutput, String> {
    let first = Inventory::new(Arc::clone(pack), raw_files(input, &HashMap::new()))
        .map_err(|e| e.to_string())?;
    let parsed = first.parse().map_err(|e| e.to_string())?;
    let repairs: HashMap<ProjectRelativePath, String> = parsed
        .iter()
        .filter(|file| file.facts().has_syntax_error())
        .filter_map(|file| {
            let path = first.file(file.id()).path();
            let fixed = language.repair_syntax(file.text())?;
            keeps_layout(file.text(), &fixed).then(|| (path.clone(), fixed))
        })
        .collect();
    let second;
    let linked = if repairs.is_empty() {
        LinkedFacts::link(parsed)
    } else {
        drop(parsed);
        second = Inventory::new(Arc::clone(pack), raw_files(input, &repairs))
            .map_err(|e| e.to_string())?;
        LinkedFacts::link(second.parse().map_err(|e| e.to_string())?)
    };
    Ok(translate(&linked, language, input, &repairs))
}

/// The sources and the manifests as the engine reads them. A repaired source has its repaired
/// text. The core read each text once: the engine gets copies of it.
fn raw_files(input: &NativeInput, repairs: &HashMap<ProjectRelativePath, String>) -> Vec<RawFile> {
    let sources = input.sources.iter().map(|source| RawFile {
        path: source.path.clone(),
        bytes: repairs
            .get(&source.path)
            .map_or(&*source.text, String::as_str)
            .as_bytes()
            .to_vec(),
    });
    let manifests = input.manifests.iter().map(|manifest| RawFile {
        path: manifest.path.clone(),
        bytes: manifest.text.as_bytes().to_vec(),
    });
    sources.chain(manifests).collect()
}

fn span(span: Span) -> (u32, u32) {
    (span.start, span.end)
}

/// The native output for linked facts.
fn translate(
    linked: &LinkedFacts<'_>,
    language: &dyn EngineLanguage,
    input: &NativeInput,
    repairs: &HashMap<ProjectRelativePath, String>,
) -> NativeOutput {
    let inventory = linked.inventory();
    let mut output = NativeOutput::default();
    let mut builtins: BTreeMap<String, VirtualSymbol> = BTreeMap::new();
    for id in inventory.ids() {
        let path = inventory.file(id).path();
        let declarations = linked
            .declarations(id)
            .map(|d| NativeDeclaration {
                span: span(d.name_span),
                name: d.name.to_owned(),
                kind: d.kind,
                of_module: false,
                whole: Some(span(d.extent)),
                outline: None,
                extent: Some(span(d.summary)),
                body: d.body.map(span),
                digests: d.digests.map(|d| BodyDigests {
                    sig: d.sig.clone(),
                    body: d.body.clone(),
                    body_tokens: d.body_tokens,
                }),
            })
            .collect();
        let references = linked
            .references(id)
            .iter()
            .map(|one| {
                let site = linked.site(id, one);
                let targets = match one.outcome() {
                    Outcome::Resolved(Target::Entity(entity)) => {
                        sites(linked, entity.sites(), &mut output.diagnostics)
                    }
                    Outcome::Resolved(Target::Module(file)) => vec![module(inventory, *file)],
                    Outcome::Resolved(Target::Builtin(kind)) => {
                        builtins
                            .entry(site.text.to_owned())
                            .or_insert_with(|| VirtualSymbol {
                                key: site.text.to_owned(),
                                identity: language.builtin_identity(site.text, *kind),
                            });
                        vec![NativeTarget::Virtual(site.text.to_owned())]
                    }
                    Outcome::Ambiguous(candidates) => {
                        let all: Vec<DefId> = candidates
                            .iter()
                            .flat_map(|e| e.sites().iter().copied())
                            .collect();
                        sites(linked, &all, &mut output.diagnostics)
                    }
                    Outcome::Unresolved(_) => Vec::new(),
                };
                NativeReference {
                    span: span(site.span),
                    role: match site.role {
                        Role::Import => ReferenceRole::Import,
                        _ => ReferenceRole::Reference,
                    },
                    targets,
                    reason: match one.outcome() {
                        Outcome::Unresolved(reason) => Some(reason.code()),
                        _ => None,
                    },
                    kind: Some(site.kind),
                    supertype: site.base.map(|b| NativeSupertype {
                        has_arguments: b.arguments,
                    }),
                }
            })
            .collect();
        output.documents.push(NativeDocument {
            path: path.clone(),
            stub: false,
            module: true,
            outline: None,
            declarations,
            references,
        });
        if repairs.contains_key(path) && !linked.file(id).facts().has_syntax_error() {
            output.diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                stage: Stage::Parse,
                file: Some(path.as_str().to_owned()),
                range: None,
                code: "repaired-syntax",
                message: REPAIRED_SYNTAX.to_owned(),
            });
        }
    }
    output.virtual_symbols = builtins.into_values().collect();
    lose_unclaimed(inventory, input, &mut output);
    for loss in linked.losses() {
        let path = match &loss.scope {
            LossScope::Path(path) => Some(path.as_str().to_owned()),
            LossScope::Run => None,
        };
        // The core reported it already, such as a manifest that the project model cannot use.
        if input.reported.contains(loss) {
            continue;
        }
        let message = if loss.reason == LossReason::SyntaxError {
            "the file has a syntax error. Its facts stay, and a name in the broken part can be missing"
                .to_owned()
        } else {
            format!("the engine lost input: {}", loss.reason)
        };
        output.lose(InputProblem::new(
            Severity::Warning,
            Stage::Parse,
            loss.reason,
            loss.scope.clone(),
            path,
            message,
        ));
    }
    output
}

/// The module of a file: the empty span at its start.
fn module(inventory: &Inventory, file: FileId) -> NativeTarget {
    NativeTarget::Declaration(inventory.file(file).path().clone(), (0, 0))
}

/// The name spans of the sites. A site that holds no declaration is an engine fault: say so.
fn sites(
    linked: &LinkedFacts<'_>,
    ids: &[DefId],
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<NativeTarget> {
    let mut targets = Vec::with_capacity(ids.len());
    for id in ids {
        let path = linked.inventory().file(id.file()).path();
        match linked.declaration(*id) {
            Some(d) => targets.push(NativeTarget::Declaration(path.clone(), span(d.name_span))),
            None => diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                stage: Stage::Reconcile,
                file: Some(path.as_str().to_owned()),
                range: None,
                code: "engine-site-without-declaration",
                message: "an entity of the engine names an import, not a declaration".to_owned(),
            }),
        }
    }
    targets
}

/// A source that the pack of the engine does not claim has no file in the inventory. The run
/// must not drop it without a word.
fn lose_unclaimed(inventory: &Inventory, input: &NativeInput, output: &mut NativeOutput) {
    for source in input.sources {
        if inventory.id_of(source.path.as_str()).is_none() {
            output.lose(InputProblem::at(
                Severity::Warning,
                Stage::Parse,
                LossReason::UnsupportedLanguage,
                source.path.as_str(),
                "skipped: the pack of the engine does not claim this file".to_owned(),
            ));
        }
    }
}
