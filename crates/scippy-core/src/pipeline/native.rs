//! The native pack path: the pack declares and resolves, the core finishes.

use super::finish::Finisher;
use super::identities::{assign_identities, identity_builder};
use super::inputs::{ManifestTexts, manifest_path, read_manifests};
use super::load::{read_source, skip_shadowed};
use super::{Doc, PackOutput, PackRun, SCHEME};
use crate::bindings::Place;
use crate::emit::SymbolInfo;
use crate::error::ScippyError;
use crate::extract::{DeclarationFact, Facts};
use crate::identity::IdentityBuilder;
use crate::language::{
    DependencyAlias, NativeAnalysis, NativeDocument, NativeInput, NativeLink, NativeManifest,
    NativeSource, NativeTarget, ReferenceRole, VirtualSymbol,
};
use crate::project::ProjectFile;
use crate::reconcile::{
    BindingOutcome, DeclarationIndex, Evidence, Reconciled, Targeting, UnresolvedReason, decide,
};
use crate::report::IndexReport;
use crate::stagelog::StageLog;
use scippy_model::{
    AnalysisEdge, DeclKind, Diagnostic, InputProblem, LossReason, ProjectRelativePath,
    ReferenceKind, Scope, Severity, SourceAnchor, Stage, SymbolId,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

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
    for problem in problems
        .into_iter()
        .chain(native.input_problems(root, &paths, &manifests))
    {
        pack_out.report.lose(problem);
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
    let name = native.manifest_name().unwrap_or_default();
    let mut native_manifests = Vec::with_capacity(manifests.len());
    for manifest in &manifests {
        let path = manifest_path(name, &manifest.folder);
        match ProjectRelativePath::new(&path) {
            Ok(path) => native_manifests.push(NativeManifest {
                path,
                text: &manifest.text,
            }),
            Err(error) => pack_out.report.lose(InputProblem::at(
                Severity::Warning,
                Stage::Discover,
                LossReason::InvalidPath,
                &path,
                format!("ignored: the manifest has no valid path: {error}"),
            )),
        }
    }
    let mark = stages.start();
    let mut output = prepared.analyze(&NativeInput {
        root,
        files: all_files,
        sources: &sources,
        manifests: &native_manifests,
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
    let mut finisher = Finisher::new(pack.scip_language().to_string(), true, &externals);
    let mut out = Vec::new();
    let mut stubs = Vec::new();
    for (doc, native_doc) in docs {
        let targeting = Targeting::new(&*model, Vec::new());
        let reconciled = reconcile_native(&index, &virtual_anchors, native_doc, &targeting);
        finisher.account(request, &mut pack_out, &doc, &reconciled);
        let built = finisher.build(doc, &reconciled, native_doc.stub);
        if native_doc.stub {
            stubs.push(built);
        } else {
            out.push(built);
        }
    }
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
            digests: None,
        });
        if d.of_module {
            facts.module_aliases.push(d.span);
        }
    }
    facts.reads = native_doc
        .references
        .iter()
        .filter(|r| r.role == ReferenceRole::Read)
        .map(|r| r.span)
        .collect();
    facts.reads.sort_unstable();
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
    // The targets of one reference location, and whether the pack says a target file is skipped.
    let mut merged: BTreeMap<SourceAnchor, (BTreeSet<Place>, bool)> = BTreeMap::new();
    for r in &native_doc.references {
        let reference = SourceAnchor {
            path: native_doc.path.clone(),
            start_byte: r.span.0,
            end_byte: r.span.1,
        };
        let (places, skipped) = merged.entry(reference).or_default();
        *skipped |= r.target_skipped;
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
        .map(|(reference, (places, skipped))| {
            // A native reference has no syntax: it names its target in one way.
            let kind = ReferenceKind::Plain;
            let mut joined: Vec<(&Place, &SymbolId)> = places
                .iter()
                .filter_map(|place| declarations.get(place).map(|symbol| (place, symbol)))
                .collect();
            let refused = targeting.refuse(declarations, &reference, kind, &mut joined, |j| j.0);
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
            // A reference to a skipped file has no target. The pack says so, and the reason is
            // more exact than the missing path.
            if skipped && resolution.outcome == BindingOutcome::Unresolved(UnresolvedReason::NoPath)
            {
                resolution.outcome = BindingOutcome::Unresolved(UnresolvedReason::TargetSkipped);
            }
            Reconciled {
                reference,
                kind,
                resolution,
                graph: None,
            }
        })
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
