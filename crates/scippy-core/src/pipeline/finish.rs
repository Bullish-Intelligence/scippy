//! The finishing stage of a document: count, trace, inheritance, and build.

use super::{Declared, Doc, PackOutput};
use crate::IndexRequest;
use crate::emit::{Document, Occurrence, SymbolInfo};
use crate::inherit::{Inheritance, Selection};
use crate::language::{HeaderSupertype, Redeclaration};
use crate::reconcile::{BindingOutcome, Reconciled};
use crate::report::{IndexReport, MultiTargetStats};
use crate::snapshot::{Capture, reference_record};
use scippy_model::{
    AnalysisEdge, Bound, DeclKind, Diagnostic, LineIndex, LossReason, LostFile,
    ProjectRelativePath, ReferenceKind, Role, Severity, Stage, SymbolId,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A method that can override or be overridden: a function that a class directly holds,
/// with a symbol that other documents can address.
pub(super) fn is_method(d: &Declared) -> bool {
    d.fact.kind == DeclKind::Function
        && !d.symbol.is_local()
        && d.scopes.last().is_some_and(|s| s.kind.is_class_like())
}

/// A member that can be one candidate of a union: a method, an attribute, or a property of a
/// class, with a symbol that other documents can address. A field is a member of its class.
pub(super) fn is_member(d: &Declared) -> bool {
    !d.symbol.is_local()
        && match d.fact.kind {
            DeclKind::Field => true,
            DeclKind::Function | DeclKind::Variable => {
                d.scopes.last().is_some_and(|s| s.kind.is_class_like())
            }
            _ => false,
        }
}

/// The innermost class declaration whose extent holds the span.
pub(super) fn enclosing_class(declared: &[Declared], start: u32, end: u32) -> Option<&Declared> {
    declared
        .iter()
        .filter(|d| d.fact.kind.is_class_like())
        .filter(|d| d.fact.extent.0 <= start && end <= d.fact.extent.1)
        .min_by_key(|d| d.fact.extent.1 - d.fact.extent.0)
}

/// The class symbol of a header, and the extent of its declaration when each declaration has
/// its own header.
type HeaderKey = (SymbolId, Option<(u32, u32)>);

/// What the language says about the classes of a project. A pack of either engine gives it.
pub(super) struct Hierarchy<'a> {
    pub redeclaration: Redeclaration,
    /// The supertypes of a class header that the runtime leaves out of the base list.
    #[allow(clippy::type_complexity)]
    pub omitted: &'a dyn Fn(&[HeaderSupertype<'_>]) -> Vec<usize>,
}

/// A class that has no C3 order gets a diagnostic, and no order: see `HierarchyFailure`.
/// `sites` holds the file and the name span of each class.
pub(super) fn report_unordered(
    inheritance: &Inheritance,
    sites: &BTreeMap<SymbolId, (String, (u32, u32))>,
    report: &mut IndexReport,
) {
    for class in inheritance.unordered() {
        let (file, range) = sites.get(&class).map_or((None, None), |(file, range)| {
            (Some(file.clone()), Some(*range))
        });
        report.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage: Stage::Reconcile,
            file,
            range,
            code: "hierarchy-inconsistent",
            message:
                "no consistent method resolution order: the supertypes of the class conflict, \
                      or they form a cycle. The index chooses no order, so a member reference that \
                      needs it keeps its graph target or stays ambiguous"
                    .to_string(),
        });
    }
}

/// Stage G: an override method implements the method that it shadows. `documents` maps each
/// method to the position of its document in `out`.
pub(super) fn link_overrides(
    inheritance: &Inheritance,
    documents: &BTreeMap<SymbolId, usize>,
    out: &mut [Document],
) {
    for (method, bases) in inheritance.overrides() {
        let Some(&at) = documents.get(&method) else {
            continue;
        };
        let symbols = &mut out[at].symbols;
        if let Ok(i) = symbols.binary_search_by(|s| s.symbol.cmp(&method)) {
            symbols[i].implements = bases.into_iter().collect();
        }
    }
}

/// Add the supertypes and the methods of the classes of one document.
pub(super) fn record_inheritance(
    doc: &Doc,
    reconciled: &[Reconciled],
    rules: &Hierarchy<'_>,
    inheritance: &mut Inheritance,
    capture: &mut Capture,
) {
    for method in doc.declared.iter().filter(|d| is_method(d)) {
        let (start, end) = method.fact.extent;
        if let Some(class) = enclosing_class(&doc.declared, start, end)
            && !class.symbol.is_local()
        {
            inheritance.add_method(&class.symbol, &method.display_name, method.symbol.clone());
        }
    }
    let annotated: HashSet<(u32, u32)> = doc.facts.annotated.iter().copied().collect();
    for member in doc.declared.iter().filter(|d| is_member(d)) {
        let (start, end) = member.fact.extent;
        if let Some(class) = enclosing_class(&doc.declared, start, end)
            && !class.symbol.is_local()
        {
            let span = (member.fact.anchor.start_byte, member.fact.anchor.end_byte);
            inheritance.add_named_member(
                &class.symbol,
                &member.display_name,
                member.symbol.clone(),
                annotated.contains(&span),
            );
        }
    }
    let resolved: HashMap<(u32, u32), &SymbolId> = reconciled
        .iter()
        .filter_map(|r| match &r.resolution.outcome {
            BindingOutcome::Resolved(symbol) => {
                Some(((r.reference.start_byte, r.reference.end_byte), symbol))
            }
            _ => None,
        })
        .collect();
    // The resolved supertypes of each class in header order, with the header facts that the
    // pack needs to tell what the runtime leaves out. A pack that says `Redeclaration::First`
    // gets one header for each declaration, in source order. Else the headers of the
    // declarations of one symbol join.
    let first = rules.redeclaration == Redeclaration::First;
    let mut headers: BTreeMap<HeaderKey, Vec<(SymbolId, bool)>> = BTreeMap::new();
    for &(start, end) in &doc.facts.supertypes {
        let (Some(class), Some(supertype)) = (
            enclosing_class(&doc.declared, start, end),
            resolved.get(&(start, end)),
        ) else {
            continue;
        };
        if !class.symbol.is_local() {
            let site = first.then_some(class.fact.extent);
            let header = headers.entry((class.symbol.clone(), site)).or_default();
            // With `First`, a supertype that is the class itself names the earlier declaration
            // of the name (`class A(A)`). It is no supertype.
            if !(first && **supertype == class.symbol) {
                if !header.iter().any(|(s, _)| s == *supertype) {
                    let arguments = doc.facts.supertype_arguments.binary_search(&(start, end));
                    header.push(((*supertype).clone(), arguments.is_ok()));
                }
                inheritance.add_supertype(&class.symbol, (*supertype).clone());
            }
            capture.edges.push(AnalysisEdge {
                kind: "inheritance".to_owned(),
                path: doc.path.as_str().to_owned(),
                source: Some(class.symbol.as_str().to_owned()),
                span: (start, end),
                reference_span: Some((start, end)),
                anchor_span: None,
                link_kind: None,
                label: None,
                state: None,
                anchor_state: None,
            });
        }
    }
    for ((class, _), header) in headers {
        // With `First`, the first declaration that names a supertype gives the order. A
        // later declaration changes neither the order nor what the runtime leaves out.
        if first {
            let bases = header.iter().map(|(s, _)| s.clone()).collect();
            if header.is_empty() || !inheritance.set_bases(&class, bases) {
                continue;
            }
        }
        let listed: Vec<HeaderSupertype<'_>> = header
            .iter()
            .map(|(symbol, has_arguments)| HeaderSupertype {
                symbol: symbol.as_str(),
                has_arguments: *has_arguments,
            })
            .collect();
        for index in (rules.omitted)(&listed) {
            if let Some((symbol, _)) = header.get(index) {
                inheritance.omit_supertype(&class, symbol.clone());
            }
        }
    }
}

/// Resolve each ambiguous reference that is an attribute override chain, and mark each other
/// ambiguous reference whose candidates are a union. Call it after the classes
/// of every document are in `inheritance`: a candidate can belong to a class of another document.
#[allow(dead_code)]
pub(super) fn mark_unions(reconciled: &mut [Reconciled], inheritance: &Inheritance) {
    for r in reconciled {
        if let BindingOutcome::Ambiguous(candidates) = &r.resolution.outcome {
            if let Some(pick) = inheritance.pick_attribute(candidates) {
                r.resolution.outcome = BindingOutcome::Resolved(pick);
                continue;
            }
            // A reference that needs the order of a failed class is competing, never a union.
            r.resolution.union = !r.resolution.unordered && inheritance.is_union(candidates);
        }
    }
}

/// Pick one candidate for each member reference whose candidates the order of the classes
/// decides. A resolved member reference can change too: an annotated declaration of the member in
/// a base class wins over the declaration that the rules found. Call it after the classes of
/// every document are in `inheritance`, and before `mark_unions`. The language rules return the
/// members of all base classes. The order between the bases is the MRO of the receiver class.
#[allow(dead_code)]
pub(super) fn order_by_mro(
    doc: &Doc,
    reconciled: &mut [Reconciled],
    inheritance: &Inheritance,
    externals: &BTreeMap<SymbolId, SymbolInfo>,
) {
    let is_external = |s: &SymbolId| externals.contains_key(s);
    let own_members: HashSet<(u32, u32)> = doc.facts.own_members.iter().copied().collect();
    for r in reconciled {
        if r.kind != Some(ReferenceKind::Member) {
            continue;
        }
        let candidates: Vec<SymbolId> = match &r.resolution.outcome {
            BindingOutcome::Resolved(symbol) => vec![symbol.clone()],
            BindingOutcome::Ambiguous(candidates) => candidates.to_vec(),
            _ => continue,
        };
        // The enclosing class is the receiver only for the own object of a method (`self.m`,
        // `cls.m`, `super().m`). `Base.m` in a class body, or `other.m`, names the member of
        // another value, so its receiver follows from the candidates.
        let own = own_members.contains(&(r.reference.start_byte, r.reference.end_byte));
        let enclosing =
            enclosing_class(&doc.declared, r.reference.start_byte, r.reference.end_byte)
                .map(|c| &c.symbol)
                .filter(|s| own && !s.is_local());
        match inheritance.choose(&candidates, enclosing, &is_external) {
            Selection::Chosen(chosen) => r.resolution.outcome = BindingOutcome::Resolved(chosen),
            // The failed hierarchy keeps the candidates as competing. It is not a union.
            Selection::NoOrder if matches!(r.resolution.outcome, BindingOutcome::Ambiguous(_)) => {
                r.resolution.unordered = true;
            }
            Selection::NoOrder | Selection::Open => {}
        }
    }
}

/// Record a file that the run accepted and did not index. The run fills the pack and the real
/// path of the file at the end.
pub(super) fn lose(report: &mut IndexReport, path: &ProjectRelativePath, reason: LossReason) {
    report.lost_files.push(LostFile {
        path: path.as_str().to_owned(),
        pack: None,
        real_path: None,
        reason,
        sha256: None,
    });
}

pub(super) fn count(report: &mut IndexReport, r: &Reconciled) {
    // A native reference has no raw ends, so it has no multi-target statistics.
    let graph = r.graph.as_ref();
    for kind in graph.map(|g| g.unjoined.as_slice()).unwrap_or_default() {
        *report.unjoined_end_kinds.entry(kind.clone()).or_default() += 1;
    }
    let (ends, shadowed, outside, value_flow_dropped) = graph.map_or((0, 0, 0, 0), |g| {
        (g.ends, g.shadowed, g.outside, g.value_flow_dropped)
    });
    let multi = ends + shadowed >= 2;
    let stats: &mut MultiTargetStats = &mut report.multi_target;
    if multi {
        stats.raw += 1;
    }
    match &r.resolution.outcome {
        BindingOutcome::Resolved(_) => {
            report.references_resolved += 1;
            if multi {
                if shadowed > 0 {
                    stats.shadow_filtered += 1;
                } else if r.resolution.refused > 0 {
                    stats.pack_refused += 1;
                } else if value_flow_dropped > 0 {
                    stats.nearest_binding += 1;
                } else if r.resolution.joined == 1 && outside > 0 {
                    stats.builtin_shadow += 1;
                } else if r.resolution.joined == 1 {
                    stats.alias_collapsed += 1;
                } else {
                    stats.same_symbol += 1;
                }
            }
        }
        BindingOutcome::Ambiguous(_) => {
            report.references_ambiguous += 1;
            if r.resolution.union {
                report.references_union += 1;
            }
            if multi {
                stats.ambiguous += 1;
            }
        }
        BindingOutcome::Unresolved(reason) => {
            report.references_unresolved += 1;
            *report.unresolved_reasons.entry(reason.code()).or_default() += 1;
            if multi {
                stats.unresolved += 1;
            }
        }
        BindingOutcome::Bounded(bound) => {
            report.references_bounded += 1;
            let kinds = &mut report.bounded_by_kind;
            match bound {
                Bound::Work => kinds.work += 1,
                Bound::QueueLength => kinds.queue_length += 1,
                Bound::ArenaCells => kinds.arena_cells += 1,
                Bound::Failed => kinds.failed += 1,
            }
            if multi {
                stats.bounded += 1;
            }
        }
    }
}

/// A path in plain text is no reference yet. See [`NOTE_MENTION`](crate::NOTE_MENTION).
fn is_mention(r: &Reconciled) -> bool {
    matches!(&r.resolution.outcome, BindingOutcome::Unresolved(reason) if reason.code() == crate::NOTE_MENTION)
}

pub(super) fn trace_line(lines: &LineIndex, r: &Reconciled) -> String {
    let at = match lines.range(r.reference.start_byte, r.reference.end_byte) {
        Ok(range) => format!("{}:{}", range.start_line + 1, range.start_character),
        Err(_) => format!("byte {}", r.reference.start_byte),
    };
    let detail = match &r.resolution.outcome {
        BindingOutcome::Resolved(symbol) => format!("resolved\t{}", symbol.as_str()),
        BindingOutcome::Ambiguous(symbols) => format!(
            "{}\t{}",
            if r.resolution.union {
                "union"
            } else {
                "ambiguous"
            },
            symbols
                .iter()
                .map(SymbolId::as_str)
                .collect::<Vec<_>>()
                .join(" | ")
        ),
        BindingOutcome::Unresolved(reason) => format!("unresolved\t{}", reason.code()),
        BindingOutcome::Bounded(bound) => format!("bounded\t{}", bound.code()),
    };
    let joined = &r.resolution;
    let rest = match &r.graph {
        Some(g) => format!(
            "ends={} shadowed={} joined={} unjoined=[{}] targets=[{}]",
            g.ends,
            g.shadowed,
            joined.joined,
            g.unjoined.join(","),
            joined.targets.join(",")
        ),
        // A native reference has no raw ends.
        None => format!(
            "joined={} targets=[{}]",
            joined.joined,
            joined.targets.join(",")
        ),
    };
    format!("{}:{at}\t{detail}\t{rest}", r.reference.path.as_str())
}

/// The finishing stage that both pack paths share. After a path reconciles a document, the
/// finisher counts the references, captures and traces them, and builds the document.
pub(super) struct Finisher<'a> {
    /// The SCIP language of the documents.
    language: String,
    /// The external symbols that a reference can resolve to.
    externals: &'a BTreeMap<SymbolId, SymbolInfo>,
    /// The external symbols that a reference resolved to.
    referenced: BTreeMap<SymbolId, SymbolInfo>,
}

impl<'a> Finisher<'a> {
    pub(super) fn new(language: String, externals: &'a BTreeMap<SymbolId, SymbolInfo>) -> Self {
        Self {
            language,
            externals,
            referenced: BTreeMap::new(),
        }
    }

    /// Count the references of one document, capture them for the snapshot, and trace them.
    pub(super) fn account(
        &mut self,
        request: &IndexRequest,
        out: &mut PackOutput,
        doc: &Doc,
        reconciled: &[Reconciled],
    ) {
        for r in reconciled {
            count(&mut out.report, r);
            out.capture.references.push(reference_record(r));
            if let BindingOutcome::Resolved(symbol) = &r.resolution.outcome
                && let Some(info) = self.externals.get(symbol)
            {
                out.report.references_external += 1;
                self.referenced
                    .entry(symbol.clone())
                    .or_insert_with(|| info.clone());
            }
        }
        if request.trace.is_some() {
            let lines = LineIndex::new(&doc.source);
            out.trace.extend(
                reconciled
                    .iter()
                    .filter(|r| !is_mention(r))
                    .map(|r| trace_line(&lines, r)),
            );
        }
    }

    /// Build the document. A stub document has no language.
    pub(super) fn build(&self, doc: Doc, reconciled: &[Reconciled], stub: bool) -> Document {
        let language = if stub { "" } else { &self.language };
        let mut built = build_document(language, doc, reconciled);
        // A stub defines a symbol only. Its sites would add a second module to a merged document.
        if stub {
            built.sites.clear();
        }
        built
    }

    /// The external symbols that the references of all documents resolved to.
    pub(super) fn into_referenced(self) -> BTreeMap<SymbolId, SymbolInfo> {
        self.referenced
    }
}

/// Build the document: a definition occurrence for each declaration,
/// and an occurrence for each reference that resolved.
/// A union reference gets one occurrence for each candidate, all at one range, in the order of
/// the symbols. SCIP allows this. Any other ambiguous reference, an unresolved reference, and a
/// bounded reference get no occurrence.
pub(super) fn build_document(language: &str, doc: Doc, reconciled: &[Reconciled]) -> Document {
    let mut occurrences = Vec::new();
    let mut symbols: BTreeMap<SymbolId, SymbolInfo> = BTreeMap::new();
    let mut defined: HashSet<(u32, u32)> = HashSet::new();
    for d in &doc.declared {
        // A module has no name token. Its definition is the empty range at the start of the
        // document, as in `scip-python`. The anchor that the engine uses can lie further on.
        let (start_byte, end_byte) = if d.fact.kind == DeclKind::Module {
            (0, 0)
        } else {
            defined.insert((d.fact.anchor.start_byte, d.fact.anchor.end_byte));
            (d.fact.anchor.start_byte, d.fact.anchor.end_byte)
        };
        occurrences.push(Occurrence {
            start_byte,
            end_byte,
            symbol: d.symbol.clone(),
            role: Role::Definition,
        });
        let info = symbols
            .entry(d.symbol.clone())
            .or_insert_with(|| SymbolInfo {
                symbol: d.symbol.clone(),
                kind: d.kind,
                display_name: d.display_name.clone(),
                implements: Vec::new(),
                references: Vec::new(),
                decl: d.decl.clone(),
            });
        // A variable can share the symbol of a class or a function and come first. The facts
        // of the class or the function replace the facts of the variable, which has no digests.
        if let (Some(have), Some(new)) = (info.decl.as_mut(), d.decl.as_ref())
            && have.sig_digest.is_none()
            && new.sig_digest.is_some()
        {
            *have = new.clone();
        }
    }
    // A second name of the module refers to the module.
    let module_symbol = doc
        .declared
        .iter()
        .find(|d| d.fact.kind == DeclKind::Module)
        .map(|d| d.symbol.clone());
    if let Some(module) = &module_symbol {
        for d in doc.declared.iter().filter(|d| {
            doc.facts
                .module_aliases
                .contains(&(d.fact.anchor.start_byte, d.fact.anchor.end_byte))
        }) {
            if let Some(info) = symbols.get_mut(&d.symbol) {
                info.references = vec![module.clone()];
            }
        }
    }
    let reads: BTreeSet<(u32, u32)> = doc.facts.reads.iter().copied().collect();
    let imports: BTreeSet<(u32, u32)> = doc.facts.imports.iter().copied().collect();
    let hidden: BTreeSet<(u32, u32)> = doc.facts.hidden.iter().copied().collect();
    for r in reconciled {
        let symbols: Vec<&SymbolId> = match &r.resolution.outcome {
            BindingOutcome::Resolved(symbol) => vec![symbol],
            BindingOutcome::Ambiguous(candidates) if r.resolution.union => {
                let mut sorted: Vec<&SymbolId> = candidates.iter().collect();
                sorted.sort();
                sorted
            }
            _ => continue,
        };
        let span = (r.reference.start_byte, r.reference.end_byte);
        // A declaration site is a definition occurrence already.
        // A reference node with an empty span has no token to mark.
        if defined.contains(&span) || span.0 >= span.1 || hidden.contains(&span) {
            continue;
        }
        let role = if imports.contains(&span) {
            Role::Import
        } else if reads.contains(&span) {
            Role::ReadAccess
        } else {
            Role::Reference
        };
        for symbol in symbols {
            occurrences.push(Occurrence {
                start_byte: span.0,
                end_byte: span.1,
                symbol: symbol.clone(),
                role,
            });
        }
    }
    let sites = super::identities::sites(&doc.declared);
    Document {
        path: doc.path,
        language: language.to_string(),
        source: doc.source,
        occurrences,
        symbols: symbols.into_values().collect(),
        sites,
    }
}
