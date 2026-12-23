//! What the pipeline captures for a result: the references, the edges, and the run context.

use std::collections::HashMap;
use std::path::PathBuf;

use scippy_model::{
    AmbiguityKind, AnalysisEdge, AnalysisInput, AnalysisReference, AnalysisSymbol, IdentityFamily,
    InputLoss, LossReason, ReferenceOutcome, Severity,
};

use crate::emit::SymbolInfo;
use crate::language::RootMode;
use crate::reconcile::{BindingOutcome, Reconciled, UnresolvedReason};
use crate::report::IndexReport;

pub(crate) fn symbol_info(s: &SymbolInfo) -> AnalysisSymbol {
    AnalysisSymbol {
        symbol: s.symbol.as_str().to_owned(),
        kind: s.kind.name().to_owned(),
        display_name: s.display_name.clone(),
        implements: s.implements.iter().map(|s| s.as_str().to_owned()).collect(),
        references: s.references.iter().map(|s| s.as_str().to_owned()).collect(),
        decl: s.decl.clone(),
    }
}

/// The record of a reconciled reference. `native` is true for a reference that a native pack
/// gave.
pub(crate) fn reference_record(r: &Reconciled, native: bool) -> AnalysisReference {
    let outcome = match &r.resolution.outcome {
        BindingOutcome::Resolved(s) => ReferenceOutcome::Resolved {
            target: s.as_str().to_owned(),
            limit: r.resolution.limited,
        },
        BindingOutcome::Ambiguous(s) => ReferenceOutcome::Ambiguous {
            candidates: s.map(|s| s.as_str().to_owned()),
            kind: if r.resolution.union {
                AmbiguityKind::Union
            } else {
                AmbiguityKind::Competing
            },
            unordered: r.resolution.unordered,
        },
        BindingOutcome::Unresolved(r) => ReferenceOutcome::Unresolved {
            reason: match r {
                UnresolvedReason::NoPath => "no-path",
                UnresolvedReason::NoDeclaration => "no-declaration",
                UnresolvedReason::NotAddressable => "not-addressable",
                UnresolvedReason::NotTargetable => "not-targetable",
                UnresolvedReason::TargetSkipped => "target-skipped",
            }
            .to_owned(),
        },
        BindingOutcome::Bounded(b) => ReferenceOutcome::Bounded { bound: *b },
    };
    AnalysisReference {
        path: r.reference.path.as_str().to_owned(),
        start: r.reference.start_byte,
        end: r.reference.end_byte,
        outcome,
        kind: (!native).then_some(r.kind),
    }
}

/// What the pipeline captures for a snapshot.
#[derive(Default)]
pub(crate) struct Capture {
    pub references: Vec<AnalysisReference>,
    pub edges: Vec<AnalysisEdge>,
}

impl Capture {
    /// Add the facts that a later part of the run captured.
    pub(crate) fn merge(&mut self, other: Capture) {
        self.references.extend(other.references);
        self.edges.extend(other.edges);
    }
}

/// What the pipeline knows about a run, beyond the facts.
pub(crate) struct RunContext {
    pub project_root: PathBuf,
    pub shards: Vec<String>,
    pub options: String,
    pub root_mode: RootMode,
    pub support_inputs: Vec<AnalysisInput>,
    /// For each document path: the pack id and the real path of a file outside the root.
    pub files: HashMap<String, (String, Option<String>)>,
    /// For each document path of a root file that no pack read in a links-only run: the real
    /// path, when a pack would accept the file in a full run.
    pub link_targets: HashMap<String, String>,
    /// For each document path of a pack: the identity family that the pack declares.
    pub identities: HashMap<String, IdentityFamily>,
}

/// The losses of a run: one for each lost file that is not shadowed, the records of the
/// producers, and the fallback for an error diagnostic that no record explains.
///
/// A record explains a diagnostic when the code of its reason is the code of the diagnostic and
/// its path is the path of the diagnostic. A diagnostic with no path needs a `Run` record.
pub(crate) fn lost_input(report: &IndexReport) -> Vec<InputLoss> {
    let mut losses: Vec<InputLoss> = report
        .lost_files
        .iter()
        .filter(|f| f.reason.file_status() != "shadowed")
        .map(|f| InputLoss::at_text(&f.path, f.reason))
        .chain(report.losses.iter().cloned())
        .collect();
    let unexplained: Vec<InputLoss> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .filter(|d| {
            !losses
                .iter()
                .any(|l| l.reason.code() == d.code && l.path() == d.file.as_deref())
        })
        .map(|_| InputLoss::run(LossReason::UnclassifiedError))
        .collect();
    losses.extend(unexplained);
    losses.sort();
    losses.dedup();
    losses
}
