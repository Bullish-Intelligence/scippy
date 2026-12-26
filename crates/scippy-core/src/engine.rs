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
//! | outside | the virtual symbol of the module, or of the name in the module |
//! | unresolved | none, and the reason of the engine |
//!
//! The adapter drops no input. A loss of the engine goes through [`NativeOutput::lose`].

use std::collections::BTreeMap;
use std::sync::Arc;

use scippy_engine::{
    DefId, FileId, Inventory, LinkedFacts, Origin, Outcome, Outside, Pack, RawFile, Route, Span,
    Target,
};
use scippy_model::{
    DeclKind, Diagnostic, InputProblem, LossReason, LossScope, Role, Severity, Stage,
};

use crate::extract::BodyDigests;
use crate::language::{
    ExternalIdentity, NativeDeclaration, NativeDocument, NativeInput, NativeOutput,
    NativeReference, NativeSupertype, NativeTarget, REPAIRED_SYNTAX, ReferenceRole, VirtualSymbol,
};

/// What the adapter needs from a language, besides its engine pack.
pub trait EngineLanguage: Send + Sync {
    /// Repair source text that the grammar rejects but the language accepts, as
    /// [`Analysis::repair_syntax`](crate::Analysis::repair_syntax) does.
    fn repair_syntax(&self, source: &str) -> Option<String>;
    /// The identity of the symbol of a name that the pack lists as built in, with what it is.
    fn builtin_identity(&self, name: &str, kind: DeclKind) -> ExternalIdentity;
    /// The identity of the symbol of a module that lies outside the project, or of a name in it.
    /// The code names it in an import, and the language does not know what the name is.
    fn outside_identity(&self, outside: &Outside) -> ExternalIdentity;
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
    let inventory =
        Inventory::new(Arc::clone(pack), raw_files(input)).map_err(|e| e.to_string())?;
    let parsed = inventory
        .parse_with(&|text| language.repair_syntax(text))
        .map_err(|e| e.to_string())?;
    Ok(translate(&LinkedFacts::link(parsed), language, input))
}

/// The sources and the manifests as the engine reads them. The core read each text once: the
/// engine gets copies of it.
fn raw_files(input: &NativeInput) -> Vec<RawFile> {
    let sources = input.sources.iter().map(|source| RawFile {
        path: source.path.clone(),
        bytes: source.text.as_bytes().to_vec(),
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
) -> NativeOutput {
    let inventory = linked.inventory();
    let mut output = NativeOutput::default();
    let mut externals: BTreeMap<String, VirtualSymbol> = BTreeMap::new();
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
                local: linked.local_binding(d.id),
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
                        externals
                            .entry(site.text.to_owned())
                            .or_insert_with(|| VirtualSymbol {
                                key: site.text.to_owned(),
                                identity: language.builtin_identity(site.text, *kind),
                            });
                        vec![NativeTarget::Virtual(site.text.to_owned())]
                    }
                    Outcome::Resolved(Target::Outside(outside)) => {
                        let key = outside_key(outside);
                        externals
                            .entry(key.clone())
                            .or_insert_with(|| VirtualSymbol {
                                key: key.clone(),
                                identity: language.outside_identity(outside),
                            });
                        vec![NativeTarget::Virtual(key)]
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
                    union: one.route() == Some(Route::Union),
                }
            })
            .collect();
        output.documents.push(NativeDocument {
            path: path.clone(),
            stub: false,
            module: true,
            outline: None,
            declarations,
            scopes: linked.nameless_scopes(id).into_iter().map(span).collect(),
            named_scopes: linked
                .named_blocks(id)
                .into_iter()
                .map(|(block, name)| (span(block), name))
                .collect(),
            references,
        });
        if linked.file(id).origin() == Origin::Repaired {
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
    output.virtual_symbols = externals.into_values().collect();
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

/// The key of the virtual symbol of an outside target. A builtin has its name for a key, and a
/// name never holds a colon, so the keys of the two kinds never meet.
fn outside_key(outside: &Outside) -> String {
    let name = outside.name().unwrap_or("");
    format!("outside:{}:{name}", outside.path().join("."))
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
