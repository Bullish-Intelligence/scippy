//! The native pack path: the pack declares and resolves, the core finishes.

use super::finish::{
    Finisher, Hierarchy, is_method, link_overrides, mark_unions, record_inheritance,
    report_unordered,
};
use super::identities::{assign_identities, containers, identity_builder};
use super::inputs::{ManifestTexts, read_claimed, read_manifests};
use super::{Doc, PackOutput, PackRun, SCHEME};
use crate::emit::SymbolInfo;
use crate::error::ScippyError;
use crate::extract::{DeclarationFact, Facts};
use crate::identity::IdentityBuilder;
use crate::inherit::Inheritance;
use crate::language::{
    DependencyAlias, HeaderSupertype, NativeAnalysis, NativeDocument, NativeInput, NativeLink,
    NativeSource, NativeTarget, ReferenceRole, VirtualSymbol,
};
use crate::project::{FoundFile, ProjectFile};
use crate::reconcile::Place;
use crate::reconcile::{
    BindingOutcome, DeclarationIndex, Evidence, Reconciled, Targeting, UnresolvedReason, decide,
};
use crate::report::IndexReport;
use crate::source::SourceStore;
use crate::stagelog::StageLog;
use scippy_model::{
    AnalysisEdge, DeclKind, Diagnostic, InputLoss, LossReason, ProjectRelativePath, ReferenceKind,
    Scope, Severity, SourceAnchor, Stage, SymbolId,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// Read the text of a file from the store. When the read fails, count the file as skipped, lose
/// it, add a diagnostic, and return `None`.
fn read_source(
    store: &SourceStore,
    file: &FoundFile,
    report: &mut IndexReport,
) -> Option<Arc<str>> {
    match store.get(file) {
        Ok(stored) => Some(Arc::clone(&stored.text)),
        Err((reason, message)) => {
            report.files_skipped += 1;
            super::finish::lose(report, &file.path, *reason);
            report.diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                stage: Stage::Discover,
                file: Some(file.path.as_str().to_string()),
                range: None,
                code: reason.code(),
                message: message.clone(),
            });
            None
        }
    }
}

/// Skip a file that another file shadows: count it, lose it, and name the winner.
fn skip_shadowed(
    report: &mut IndexReport,
    path: &ProjectRelativePath,
    winner: &ProjectRelativePath,
) {
    report.files_shadowed += 1;
    super::finish::lose(report, path, LossReason::ShadowedFile);
    report.diagnostics.push(Diagnostic {
        severity: Severity::Warning,
        stage: Stage::Identity,
        file: Some(path.as_str().to_string()),
        range: None,
        code: LossReason::ShadowedFile.code(),
        message: format!(
            "skipped: {} shadows this file, so no import reaches it",
            winner.as_str()
        ),
    });
}

/// Index the files of a native pack: the pack declares and resolves, the core finishes.
///
/// The pack gives declarations and the targets of each reference. The core joins each target to a
/// declaration by document and span, applies the policy of the project model, assigns the symbol
/// identities, and builds the documents. The path rules of Stack Graphs have nothing to act on,
/// because a native reference has no paths. The shared outcome function decides each reference.
pub(super) fn index_native_pack(
    run: &PackRun,
    native: &dyn NativeAnalysis,
    all_files: &[ProjectFile],
    manifest_texts: &ManifestTexts,
    shards: &[ProjectRelativePath],
    aliases: &[DependencyAlias],
) -> Result<PackOutput, ScippyError> {
    let PackRun {
        pack,
        prepared,
        root,
        files,
        store,
        request,
        ..
    } = *run;
    let mut pack_out = PackOutput::default();
    let mut stages = StageLog::new();
    // The project model comes first: it names the files that another file shadows.
    let paths: Vec<ProjectRelativePath> = files.iter().map(|f| f.path.clone()).collect();
    let (manifests, problems) = native
        .manifest_name()
        .map(|name| read_manifests(manifest_texts, name, shards, aliases))
        .unwrap_or_default();
    let mut reported: Vec<InputLoss> = Vec::new();
    for problem in problems
        .into_iter()
        .chain(native.input_problems(root, &paths, &manifests))
    {
        reported.push(problem.loss().clone());
        pack_out.report.lose(problem);
    }
    // The manifests that the pack reads. The project model reads the ones of the root and of the
    // shards: a problem that it reported is not reported twice.
    let (native_manifests, problems) =
        read_claimed(manifest_texts, &prepared.manifest_files(all_files));
    for problem in problems {
        if !reported.contains(problem.loss()) {
            reported.push(problem.loss().clone());
            pack_out.report.lose(problem);
        }
    }
    let model = native.project_model(root, &paths, &manifests);
    // Read the files that the pack accepts.
    let mark = stages.start();
    let mut sources: Vec<NativeSource> = Vec::with_capacity(files.len());
    for file in files {
        if let Some(winner) = model.shadowed_by(&file.path) {
            skip_shadowed(&mut pack_out.report, &file.path, &winner);
        } else if let Some(text) = read_source(store, file, &mut pack_out.report) {
            sources.push(NativeSource {
                path: file.path.clone(),
                text,
            });
        }
    }
    stages.add("read_sources", mark);
    let mark = stages.start();
    let mut output = prepared.analyze(&NativeInput {
        root,
        files: all_files,
        sources: &sources,
        manifests: &native_manifests,
        reported: &reported,
    });
    stages.add("analyze", mark);
    pack_out.report.losses.extend(output.take_losses());
    pack_out.report.diagnostics.extend(output.diagnostics);
    pack_out
        .capture
        .edges
        .extend(output.links.iter().map(link_edge));

    let package = model.package().unwrap_or_else(|| native.default_package());
    let mut builder = identity_builder(request, package);
    let mut texts: HashMap<ProjectRelativePath, Arc<str>> =
        sources.into_iter().map(|s| (s.path, s.text)).collect();

    // Stage F: assign identities. Each document gets its facts from the declarations of the pack.
    let mark = stages.start();
    let mut index = DeclarationIndex::default();
    let mut docs: Vec<(Doc, &NativeDocument)> = Vec::with_capacity(output.documents.len());
    for native_doc in &output.documents {
        let source: Arc<str> = if native_doc.stub {
            Arc::from("")
        } else {
            texts.remove(&native_doc.path).unwrap_or_default()
        };
        let facts = native_facts(native_doc, source.len());
        let mut doc = Doc {
            path: native_doc.path.clone(),
            source,
            facts,
            declared: Vec::new(),
        };
        doc.declared = assign_identities(&*model, &mut builder, &doc)?;
        join_outlines(&mut doc, native_doc);
        pack_out.report.declarations += doc.declared.len();
        for d in &doc.declared {
            index.insert_scoped(
                d.fact.anchor.clone(),
                d.symbol.clone(),
                d.scopes.clone(),
                d.declaration.clone(),
            );
        }
        docs.push((doc, native_doc));
    }

    stages.add("identities", mark);

    // The symbols that no document declares. A reference to one of them is external.
    let (externals, virtual_anchors) =
        declare_virtual(&output.virtual_symbols, &mut index, &mut pack_out.report)?;

    // Stage E: reconcile. Stage G: build the documents.
    let mark = stages.start();
    let mut finisher = Finisher::new(pack.scip_language().to_string(), &externals);
    let omitted = |header: &[HeaderSupertype<'_>]| native.omitted_supertypes(header);
    let hierarchy = Hierarchy {
        redeclaration: native.redeclaration(),
        omitted: &omitted,
    };
    let mut inheritance = Inheritance::new(native.hierarchy_failure());
    // The position in `out` of the document that defines each method, and the file and the name
    // span of each class.
    let mut method_documents: BTreeMap<SymbolId, usize> = BTreeMap::new();
    let mut class_sites: BTreeMap<SymbolId, (String, (u32, u32))> = BTreeMap::new();
    // The classes of every document come before the outcomes: a candidate of a union can belong to
    // a class of a later document.
    let mut decided: Vec<(Doc, bool, Vec<Reconciled>)> = Vec::with_capacity(docs.len());
    let mut documents = 0;
    for (doc, native_doc) in docs {
        let targeting = Targeting::new(&*model, containers(&doc.facts));
        let reconciled = reconcile_native(&index, &virtual_anchors, native_doc, &targeting);
        record_inheritance(
            &doc,
            &reconciled,
            &hierarchy,
            &mut inheritance,
            &mut pack_out.capture,
        );
        if !native_doc.stub {
            for d in doc.declared.iter().filter(|d| is_method(d)) {
                method_documents.insert(d.symbol.clone(), documents);
            }
            for d in doc.declared.iter().filter(|d| d.fact.kind.is_class_like()) {
                class_sites.entry(d.symbol.clone()).or_insert_with(|| {
                    (
                        doc.path.as_str().to_owned(),
                        (d.fact.anchor.start_byte, d.fact.anchor.end_byte),
                    )
                });
            }
            documents += 1;
        }
        decided.push((doc, native_doc.stub, reconciled));
    }
    let mut out = Vec::with_capacity(documents);
    let mut stubs = Vec::new();
    for (doc, stub, mut reconciled) in decided {
        mark_unions(&mut reconciled, &inheritance);
        finisher.account(request, &mut pack_out, &doc, &reconciled);
        let built = finisher.build(doc, &reconciled, stub);
        if stub {
            stubs.push(built);
        } else {
            out.push(built);
        }
    }
    report_unordered(&inheritance, &class_sites, &mut pack_out.report);
    link_overrides(&inheritance, &method_documents, &mut out);
    stages.add("reconcile_build", mark);
    stages.print(&format!("native-{}", pack.id()));
    pack_out.documents = out;
    pack_out.stubs = stubs;
    pack_out.external_symbols = finisher.into_referenced();
    Ok(pack_out)
}

/// The facts of a native document: its module, its declarations, and its reads.
fn native_facts(native_doc: &NativeDocument, source_len: usize) -> Facts {
    let anchor = |span: (u32, u32)| SourceAnchor {
        path: native_doc.path.clone(),
        start_byte: span.0,
        end_byte: span.1,
    };
    let mut facts = Facts::default();
    if native_doc.module {
        facts.module = Some(DeclarationFact {
            anchor: anchor((0, 0)),
            name: String::new(),
            kind: DeclKind::Module,
            extent: (0, source_len as u32),
            summary: (0, source_len as u32),
            body: None,
            extra_anchors: Vec::new(),
            digests: None,
            local: None,
        });
    }
    for d in &native_doc.declarations {
        facts.declarations.push(DeclarationFact {
            anchor: anchor(d.span),
            name: d.name.clone(),
            kind: d.kind,
            extent: d.whole.unwrap_or(d.span),
            summary: d.extent.unwrap_or(d.span),
            body: d.body,
            extra_anchors: Vec::new(),
            digests: d.digests.clone(),
            local: d.local,
        });
        if d.of_module {
            facts.module_aliases.push(d.span);
        }
    }
    facts.scopes = native_doc.scopes.clone();
    facts.named_scopes = native_doc.named_scopes.clone();
    facts.reads = native_doc
        .references
        .iter()
        .filter(|r| r.role == ReferenceRole::Read)
        .map(|r| r.span)
        .collect();
    facts.reads.sort_unstable();
    facts.imports = native_doc
        .references
        .iter()
        .filter(|r| r.role == ReferenceRole::Import)
        .map(|r| r.span)
        .collect();
    facts.imports.sort_unstable();
    let mut supertypes: Vec<_> = native_doc
        .references
        .iter()
        .filter_map(|r| r.supertype.map(|s| (r.span, s.has_arguments)))
        .collect();
    supertypes.sort_unstable();
    facts.supertypes = supertypes.iter().map(|(span, _)| *span).collect();
    facts.supertype_arguments = supertypes
        .iter()
        .filter(|(_, arguments)| *arguments)
        .map(|(span, _)| *span)
        .collect();
    facts
}

/// Join the outline records of a document and its declarations to the declarations, by span.
fn join_outlines(doc: &mut Doc, native_doc: &NativeDocument) {
    let outlines: HashMap<(u32, u32), &scippy_model::OutlineRecord> = native_doc
        .declarations
        .iter()
        .filter_map(|d| d.outline.as_ref().map(|n| (d.span, n)))
        .collect();
    for d in &mut doc.declared {
        let record = if d.fact.kind == DeclKind::Module {
            native_doc.outline.as_ref()
        } else {
            let anchor = &d.fact.anchor;
            outlines.get(&(anchor.start_byte, anchor.end_byte)).copied()
        };
        if let (Some(record), Some(decl)) = (record, d.decl.as_mut()) {
            decl.outline = Some(record.clone());
        }
    }
}

/// The anchor of each virtual symbol, by the key that the pack gave it.
type VirtualAnchors<'a> = HashMap<&'a str, SourceAnchor>;

/// Declare the symbols that no document declares. A reference to one of them is external.
/// Return the external symbols, and the anchor of each virtual symbol by key.
fn declare_virtual<'a>(
    virtual_symbols: &'a [VirtualSymbol],
    index: &mut DeclarationIndex,
    report: &mut IndexReport,
) -> Result<(BTreeMap<SymbolId, SymbolInfo>, VirtualAnchors<'a>), ScippyError> {
    let mut externals: BTreeMap<SymbolId, SymbolInfo> = BTreeMap::new();
    let mut virtual_anchors = VirtualAnchors::new();
    for (n, virtual_symbol) in virtual_symbols.iter().enumerate() {
        let identity = &virtual_symbol.identity;
        match IdentityBuilder::new(SCHEME, identity.package.clone()).symbol(&identity.descriptors) {
            Ok(symbol) => {
                let anchor = SourceAnchor {
                    path: ProjectRelativePath::new("<virtual>")?,
                    start_byte: n as u32,
                    end_byte: n as u32 + 1,
                };
                index.insert_external_scoped(
                    anchor.clone(),
                    symbol.clone(),
                    Vec::new(),
                    Scope {
                        kind: DeclKind::Variable,
                        name: identity.display_name.clone(),
                    },
                );
                virtual_anchors.insert(&virtual_symbol.key, anchor);
                externals.entry(symbol.clone()).or_insert(SymbolInfo {
                    symbol,
                    kind: identity.kind,
                    display_name: identity.display_name.clone(),
                    implements: Vec::new(),
                    references: Vec::new(),
                    decl: None,
                });
            }
            Err(error) => report.diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                stage: Stage::Identity,
                file: None,
                range: None,
                code: "external-symbol-invalid",
                message: error.to_string(),
            }),
        }
    }
    Ok((externals, virtual_anchors))
}

/// What the references of a native document at one span give together.
#[derive(Default)]
struct Merged {
    places: BTreeSet<Place>,
    reason: Option<&'static str>,
    kind: Option<ReferenceKind>,
    /// A reference at the span names targets that compete.
    competing: bool,
}

/// Decide the outcome of each reference of a native document. The targets of the pack are the
/// candidates. The core joins each target to a declaration by document and span.
///
/// References at one span merge. The result is sorted by span.
fn reconcile_native(
    declarations: &DeclarationIndex,
    virtual_anchors: &HashMap<&str, SourceAnchor>,
    native_doc: &NativeDocument,
    targeting: &Targeting,
) -> Vec<Reconciled> {
    // The targets of one reference location, the reason that the pack gives when it has none, and
    // the kind of the reference.
    let mut merged: BTreeMap<SourceAnchor, Merged> = BTreeMap::new();
    for r in &native_doc.references {
        let reference = SourceAnchor {
            path: native_doc.path.clone(),
            start_byte: r.span.0,
            end_byte: r.span.1,
        };
        let Merged {
            places,
            reason,
            kind,
            competing,
        } = merged.entry(reference).or_default();
        *competing |= !r.union;
        *reason = reason.or(r.reason);
        *kind = kind.or(r.kind);
        places.extend(r.targets.iter().filter_map(|target| match target {
            NativeTarget::Declaration(path, span) => Some(Place {
                anchor: SourceAnchor {
                    path: path.clone(),
                    start_byte: span.0,
                    end_byte: span.1,
                },
                external: false,
            }),
            NativeTarget::Virtual(key) => virtual_anchors.get(key.as_str()).map(|anchor| Place {
                anchor: anchor.clone(),
                external: true,
            }),
        }));
    }
    merged
        .into_iter()
        .map(
            |(
                reference,
                Merged {
                    places,
                    reason,
                    kind,
                    competing,
                },
            )| {
                // The policy of the model reads a kind. A pack that says none names its target
                // in one way.
                let policy_kind = kind.unwrap_or(ReferenceKind::Plain);
                let mut joined: Vec<(&Place, &SymbolId)> = places
                    .iter()
                    .filter_map(|place| declarations.get(place).map(|symbol| (place, symbol)))
                    .collect();
                let refused =
                    targeting.refuse(declarations, &reference, policy_kind, &mut joined, |j| j.0);
                let project_joined = joined.iter().filter(|(place, _)| !place.external).count();
                let mut resolution = decide(
                    declarations,
                    &reference,
                    &joined,
                    Evidence {
                        found: !places.is_empty(),
                        refused,
                        joined: project_joined,
                        bound: None,
                        nearest: false,
                    },
                );
                // A reference that the pack found no target for has the reason of the pack. It is more
                // exact than the missing path.
                if let Some(code) = reason
                    && resolution.outcome == BindingOutcome::Unresolved(UnresolvedReason::NoPath)
                {
                    resolution.outcome = BindingOutcome::Unresolved(UnresolvedReason::Pack(code));
                }
                resolution.union =
                    !competing && matches!(resolution.outcome, BindingOutcome::Ambiguous(_));
                Reconciled {
                    reference,
                    kind,
                    resolution,
                    graph: None,
                }
            },
        )
        .collect()
}

/// The edge that a link or an embed of a native pack adds to the snapshot.
fn link_edge(link: &NativeLink) -> AnalysisEdge {
    AnalysisEdge {
        kind: if link.embed { "embed" } else { "link" }.to_owned(),
        path: link.path.as_str().to_owned(),
        source: None,
        span: link.span,
        reference_span: link.reference_span,
        anchor_span: link.anchor_span,
        link_kind: Some(link.kind.clone()),
        label: link.label.clone(),
        state: Some(link.state.to_owned()),
        anchor_state: Some(link.anchor_state.to_owned()),
    }
}
