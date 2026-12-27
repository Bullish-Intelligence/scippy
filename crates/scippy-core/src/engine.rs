//! The adapter from the Scippy engine to the pack contract.
//!
//! [`analyze_with_engine`] gives the engine the text that the core read, and it turns the linked
//! facts into a [`PackOutput`]. It reads no file and holds no language name: the pack of the
//! language gives the engine pack and an [`EngineLanguage`].
//!
//! The engine decides each outcome, and the adapter only translates its ids into positions:
//!
//! | Outcome | Targets of the reference |
//! |---|---|
//! | one entity | each of its declarations |
//! | ambiguous | the declarations of every candidate |
//! | module | the module of its document |
//! | builtin | the outside entity of the name |
//! | outside | the outside entity of the module, or of the name in the module |
//! | unresolved | none, and the reason of the engine |
//!
//! The adapter drops no input. A loss of the engine goes through [`PackOutput::lose`].

use std::collections::HashMap;
use std::sync::Arc;

use scippy_engine::{
    DefId, Inventory, LinkedFacts, Origin, Outcome, Outside, Pack, RawFile, Route, Span, Target,
};
use scippy_model::{
    DeclKind, Diagnostic, Digests, InputProblem, LossReason, LossScope, Role, Severity, Stage,
};

use crate::language::{
    OutsideIdentity, PackDeclaration, PackDocument, PackInput, PackOutput, PackReference,
    PackTarget,
};

/// What the adapter needs from a language, besides its engine pack.
pub trait EngineLanguage: Send + Sync {
    /// Repair source text that the grammar rejects but the language accepts. The repair keeps
    /// every byte offset. `None`: there is nothing to repair. The default repairs nothing.
    fn repair_syntax(&self, source: &str) -> Option<String> {
        let _ = source;
        None
    }
    /// The identity of a name that the pack lists as built in, with what it is, or of a member of
    /// the built-in class `class`.
    fn builtin_identity(&self, class: Option<&str>, name: &str, kind: DeclKind) -> OutsideIdentity;
    /// The identity of a module that lies outside the project, or of a name in it. The code names
    /// it in an import, and the language does not know what the name is.
    fn outside_identity(&self, outside: &Outside) -> OutsideIdentity;
}

/// The text of the warning for a file that a pack repaired.
const REPAIRED_SYNTAX: &str = "the grammar rejects this file. The pack repaired the syntax that it does not know. A repair can blank text, and a name in blanked text gets no occurrence";

/// Index the sources and the manifests of `input` with the engine.
///
/// A file with a syntax error first gets the repair of the language. If it still fails, its facts
/// stay and the loss is reported. If the engine cannot run, every source is lost.
pub fn analyze_with_engine(
    pack: &Arc<Pack>,
    language: &dyn EngineLanguage,
    input: &PackInput,
) -> PackOutput {
    run(pack, language, input).unwrap_or_else(|message| {
        let mut output = PackOutput::default();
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
    input: &PackInput,
) -> Result<PackOutput, String> {
    let inventory =
        Inventory::new(Arc::clone(pack), raw_files(input)).map_err(|e| e.to_string())?;
    let parsed = inventory
        .parse_with(&|text| language.repair_syntax(text))
        .map_err(|e| e.to_string())?;
    Ok(translate(&LinkedFacts::link(parsed), language, input))
}

/// The sources and the manifests as the engine reads them. The core read each text once: the
/// engine gets copies of it.
fn raw_files(input: &PackInput) -> Vec<RawFile> {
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

/// The outside entities that the references name, each one once.
#[derive(Default)]
struct OutsideList {
    list: Vec<OutsideIdentity>,
    /// By the built-in class, for a member of one, and the name.
    builtins: HashMap<(Option<String>, String), usize>,
    outside: HashMap<Outside, usize>,
}

impl OutsideList {
    fn builtin(
        &mut self,
        language: &dyn EngineLanguage,
        class: Option<&str>,
        name: &str,
        kind: DeclKind,
    ) -> PackTarget {
        let key = (class.map(str::to_owned), name.to_owned());
        let at = *self.builtins.entry(key).or_insert_with(|| {
            self.list.push(language.builtin_identity(class, name, kind));
            self.list.len() - 1
        });
        PackTarget::Outside(at)
    }

    fn outside(&mut self, language: &dyn EngineLanguage, outside: &Outside) -> PackTarget {
        let at = *self.outside.entry(outside.clone()).or_insert_with(|| {
            self.list.push(language.outside_identity(outside));
            self.list.len() - 1
        });
        PackTarget::Outside(at)
    }
}

/// The pack output for linked facts. The document of a file has the position of the file.
fn translate(
    linked: &LinkedFacts<'_>,
    language: &dyn EngineLanguage,
    input: &PackInput,
) -> PackOutput {
    let inventory = linked.inventory();
    let mut output = PackOutput::default();
    let mut outside = OutsideList::default();
    let documents: HashMap<_, usize> = inventory.ids().zip(0..).collect();
    let declarations: HashMap<DefId, usize> = inventory
        .ids()
        .flat_map(|file| linked.declarations(file).map(|d| d.id).zip(0..))
        .collect();
    for id in inventory.ids() {
        let path = inventory.file(id).path();
        let mut document = PackDocument::new(path.clone());
        document.declarations = linked
            .declarations(id)
            .map(|d| PackDeclaration {
                span: span(d.name_span),
                name: d.name.to_owned(),
                kind: d.kind,
                whole: span(d.extent),
                summary: span(d.summary),
                body: d.body.map(span),
                digests: d.digests.map(|d| Digests {
                    signature: Some(d.sig.clone()),
                    body: Some(d.body.clone()),
                    body_tokens: Some(d.body_tokens),
                }),
                outline: None,
                local: linked.local_binding(d.id),
            })
            .collect();
        document.scopes = linked.nameless_scopes(id).into_iter().map(span).collect();
        document.named_scopes = linked
            .named_blocks(id)
            .into_iter()
            .map(|(block, name)| (span(block), name))
            .collect();
        for one in linked.references(id) {
            let site = linked.site(id, one);
            let mut targets = Vec::new();
            // A site without a declaration is an engine fault: say so.
            let mut entity = |sites: &[DefId]| {
                for def in sites {
                    match declarations.get(def) {
                        Some(&declaration) => targets.push(PackTarget::Declaration {
                            document: documents[&def.file()],
                            declaration,
                        }),
                        None => output.diagnostics.push(Diagnostic {
                            severity: Severity::Warning,
                            stage: Stage::Resolve,
                            file: Some(path.as_str().to_owned()),
                            range: Some(span(site.span)),
                            code: "engine-site-without-declaration",
                            message: "an entity of the engine names an import, not a declaration"
                                .to_owned(),
                        }),
                    }
                }
            };
            let mut reason = None;
            match one.outcome() {
                Outcome::Resolved(Target::Entity(one)) => entity(one.sites()),
                Outcome::Ambiguous(all) => all.iter().for_each(|one| entity(one.sites())),
                Outcome::Resolved(Target::Module(file)) => {
                    targets.push(PackTarget::Module(documents[file]));
                }
                Outcome::Resolved(Target::Builtin(kind)) => {
                    targets.push(outside.builtin(language, None, site.text, *kind));
                }
                Outcome::Resolved(Target::BuiltinMember { class, kind }) => {
                    targets.push(outside.builtin(language, Some(class), site.text, *kind));
                }
                Outcome::Resolved(Target::Outside(what)) => {
                    targets.push(outside.outside(language, what));
                }
                Outcome::Unresolved(why) => reason = Some(why.code()),
            }
            document.references.push(PackReference {
                span: span(site.span),
                import: site.role == Role::Import,
                targets,
                reason,
                kind: Some(site.kind),
                supertype_of: site.base.and_then(|b| declarations.get(&b.class).copied()),
                union: one.route() == Some(Route::Union),
                unordered: one.route() == Some(Route::Unordered),
            });
        }
        output.documents.push(document);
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
    output.outside = outside.list;
    report_unordered(linked, &mut output);
    lose_unclaimed(inventory, input, &mut output);
    lose_all(linked, input, &mut output);
    output
}

/// A class without an order of its bases gets a warning. A member that needs the order stays
/// ambiguous, or without a target.
fn report_unordered(linked: &LinkedFacts<'_>, output: &mut PackOutput) {
    for class in linked.unordered_classes() {
        output.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage: Stage::Resolve,
            file: Some(linked.inventory().file(class.id.file()).path().to_string()),
            range: Some(span(class.name_span)),
            code: "hierarchy-inconsistent",
            message: "no consistent method resolution order: the supertypes of the class \
                      conflict, or they form a cycle. The index chooses no order, so a member \
                      reference that needs it has no single target"
                .to_owned(),
        });
    }
}

/// Report what the engine lost. The run can have reported it already, such as a manifest that the
/// project model cannot use.
fn lose_all(linked: &LinkedFacts<'_>, input: &PackInput, output: &mut PackOutput) {
    for loss in linked.losses() {
        if input.reported.contains(loss) {
            continue;
        }
        let path = match &loss.scope {
            LossScope::Path(path) => Some(path.as_str().to_owned()),
            LossScope::Run => None,
        };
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
}

/// A source that the pack of the engine does not claim has no file in the inventory. The run
/// must not drop it without a word.
fn lose_unclaimed(inventory: &Inventory, input: &PackInput, output: &mut PackOutput) {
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
