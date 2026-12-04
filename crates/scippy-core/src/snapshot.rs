//! The structured analysis of one run. The crate `scippy-metalayer` stores it.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bindings::Bound;
use crate::emit::{self, IndexData, Role, SymbolInfo};
use crate::error::ScippyError;
use crate::language::{IdentityFamily, ReferenceKind, RootMode};
use crate::loss::{InputLoss, UNCLASSIFIED_ERROR};
use crate::reconcile::{BindingOutcome, Reconciled, UnresolvedReason};
use crate::report::IndexReport;

/// A document and its indexed occurrences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisDocument {
    pub path: String,
    pub language: String,
    /// The id of the language pack that indexed the file. It is `None` for a stub document.
    #[serde(default)]
    pub pack: Option<String>,
    /// The identity family that the pack declares. A stub document or a file that no pack
    /// claims has the code family. The snapshot leaves out the code family.
    #[serde(default, skip_serializing_if = "IdentityFamily::is_code")]
    pub identity: IdentityFamily,
    /// Where the run read a file that lies outside the project root. `None` for a file below it.
    #[serde(default)]
    pub real_path: Option<String>,
    /// The SHA-256 of the bytes that the run read, as lowercase hex. It is `None` for a stub
    /// document, which has no text of its own.
    #[serde(default)]
    pub sha256: Option<String>,
    pub source: String,
    /// True when the file on disk differs, at the end of the run, from `source`. The facts come
    /// from `source`, which the run read once. The file is not lost.
    #[serde(default)]
    pub stale: bool,
    pub occurrences: Vec<AnalysisOccurrence>,
    pub symbols: Vec<AnalysisSymbol>,
    /// The definition sites of the global symbols of the document, sorted by extent start, then
    /// by extent end, longest first. A stub document has none.
    #[serde(default)]
    pub sites: Vec<AnalysisSite>,
}

/// One definition site of a global symbol: a place where a declaration binds the symbol. A symbol
/// has one site for each declaration of it. A method that a property also binds has two sites.
///
/// A local symbol and a node without a name, such as an arrow function, have no site.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisSite {
    /// The SCIP symbol that the site binds.
    pub symbol: String,
    /// The kind of the declaration at the site, in lower snake case. See `DeclKind::code`.
    /// It describes the syntax of the site: an assignment site of a method symbol is a
    /// `variable` or a `field`.
    pub kind: String,
    /// The display name of the symbol.
    pub name: String,
    /// The span of the declared identifier. The module has an empty span at its start.
    pub anchor: (u32, u32),
    /// The span that a summary covers, in bytes. See `DeclarationFact::summary`.
    pub extent: (u32, u32),
    /// The span of the body, when the site has one.
    pub body: Option<(u32, u32)>,
    /// The index, in the sites of the document, of the innermost site whose extent holds this
    /// extent. It is `None` for the module.
    pub container: Option<u32>,
}

/// An indexed occurrence. Positions are byte offsets in the document source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisOccurrence {
    pub start: u32,
    pub end: u32,
    pub symbol: String,
    pub role: String,
}

/// Information about a declared symbol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisSymbol {
    pub symbol: String,
    pub kind: String,
    pub display_name: String,
    pub implements: Vec<String>,
    pub references: Vec<String>,
    /// The facts that the identity store needs. It is `Some` for a global declaration and for
    /// a parameter of a global function or method. It is `None` for any other symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decl: Option<DeclRecord>,
}

/// The facts of a declaration that find it again after an edit, a move, or a rename.
///
/// The snapshot carries them. The SCIP index and the facts store do not.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeclRecord {
    /// The display names of the enclosing declarations, from the outermost to the innermost.
    /// The module is not in the list. For a parameter, the last name is the function.
    pub container: Vec<String>,
    /// The SCIP symbol of the function or method that holds a parameter. It is `None` for any
    /// other declaration. The identity key of a parameter is this parent and its name.
    pub parent: Option<String>,
    /// The digest of the tokens outside the body and outside the name, as 32 lowercase hex
    /// digits. It is `None` for a declaration without a `body` field.
    pub sig_digest: Option<String>,
    /// The digest of the tokens of the `body` field, as 32 lowercase hex digits. It is `None`
    /// for a declaration without a `body` field.
    pub body_digest: Option<String>,
    /// The number of named tree-sitter nodes in the body, comments excluded.
    pub body_tokens: Option<u32>,
    /// The record of a pack that gives its entities a stable identity of their own: a document,
    /// a section, or a block. It is `None` for any other symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<OutlineRecord>,
}

/// What an [`OutlineRecord`] describes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutlineKind {
    /// The document itself.
    #[default]
    Document,
    /// A section of a document, with a level and a text.
    Section,
    /// A block of a document, with an id.
    Block,
}

/// The facts of a pack-defined entity that find it again after an edit, a move, or a rename.
///
/// A pack of the notes identity family gives one record to each document, section, and block
/// that has an entity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineRecord {
    /// What the record describes.
    pub kind: OutlineKind,
    /// The stable id that the author wrote for a document, when the document has a valid one.
    pub external_id: Option<String>,
    /// The level of a section, from 1 to 6.
    pub level: Option<u8>,
    /// The texts of the enclosing sections of a section, from the outermost to the innermost.
    pub ancestors: Vec<String>,
    /// The text of a section, without its marks and without a `~N` suffix.
    pub text: Option<String>,
    /// The place of a section among the sections with the same text and the same ancestors,
    /// counted from 0.
    pub ordinal: Option<u32>,
    /// The digest of the body of a section, as 32 lowercase hex digits. The body runs from
    /// the line after the section head to the next section of the same or a higher level. The
    /// digest reads the text with white space normalized. It does not read the text of the head.
    pub section_digest: Option<String>,
    /// The number of words in the body of the section.
    pub section_tokens: Option<u32>,
    /// The id of a block, without its caret.
    pub block_id: Option<String>,
}

fn symbol_info(s: &SymbolInfo) -> AnalysisSymbol {
    AnalysisSymbol {
        symbol: s.symbol.as_str().to_owned(),
        kind: format!("{:?}", s.kind),
        display_name: s.display_name.clone(),
        implements: s.implements.iter().map(|s| s.as_str().to_owned()).collect(),
        references: s.references.iter().map(|s| s.as_str().to_owned()).collect(),
        decl: s.decl.clone(),
    }
}

/// A diagnostic with its machine-readable code and source range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisDiagnostic {
    pub severity: String,
    pub stage: String,
    pub file: Option<String>,
    pub range: Option<(u32, u32)>,
    pub code: String,
    pub message: String,
}

/// Why an ambiguous reference has several candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AmbiguityKind {
    /// The analysis found several targets and cannot choose.
    Competing,
    /// The language supports all targets at once, for example a union type.
    Union,
}

impl AmbiguityKind {
    /// The stable text form: `competing` or `union`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Competing => "competing",
            Self::Union => "union",
        }
    }

    /// The kind with this stable text, or `None` for an unknown text.
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "competing" => Some(Self::Competing),
            "union" => Some(Self::Union),
            _ => None,
        }
    }
}

/// The result of one reference search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReferenceOutcome {
    /// One target. `limit` is the bound that stopped the search: the result is the nearest
    /// binding, and other targets can exist. The text form of a bound is `work`,
    /// `queue-length`, `arena-cells`, or `failed`.
    Resolved {
        target: String,
        #[serde(default)]
        limit: Option<Bound>,
    },
    /// Several candidates, in a fixed order.
    Ambiguous {
        candidates: Vec<String>,
        kind: AmbiguityKind,
    },
    /// No target, with the reason code.
    Unresolved { reason: String },
    /// A bound stopped the search before it found a target.
    Bounded { bound: Bound },
}

/// A reference, including references that have no target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisReference {
    pub path: String,
    pub start: u32,
    pub end: u32,
    pub outcome: ReferenceOutcome,
    /// How the reference names its target in the source. It is `None` for a reference of a
    /// native pack, which has no such distinction. The text form is `plain`, `member`, or
    /// `keyword`.
    #[serde(default)]
    pub kind: Option<ReferenceKind>,
}

impl AnalysisReference {
    /// `native` is true for a reference that a native pack gave.
    pub(crate) fn from_reconciled(r: &Reconciled, native: bool) -> Self {
        let outcome = match &r.outcome {
            BindingOutcome::Resolved(s) => ReferenceOutcome::Resolved {
                target: s.as_str().to_owned(),
                limit: r.limited,
            },
            BindingOutcome::Ambiguous(s) => ReferenceOutcome::Ambiguous {
                candidates: s.iter().map(|s| s.as_str().to_owned()).collect(),
                kind: if r.union {
                    AmbiguityKind::Union
                } else {
                    AmbiguityKind::Competing
                },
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
        Self {
            path: r.reference.path.as_str().to_owned(),
            start: r.reference.start_byte,
            end: r.reference.end_byte,
            outcome,
            kind: (!native).then_some(r.kind),
        }
    }

    /// True when a search stopped at a limit: the outcome is bounded, or it keeps the nearest
    /// binding of a stopped search.
    pub fn is_inexact(&self) -> bool {
        matches!(
            self.outcome,
            ReferenceOutcome::Bounded { .. } | ReferenceOutcome::Resolved { limit: Some(_), .. }
        )
    }
}

/// An edge that a declaration or a link adds to the references: an inheritance edge, or a link
/// or an embed of a native pack. A reference carries the target. An edge names its references
/// by span, and the store joins them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisEdge {
    /// `inheritance`, `link`, or `embed`.
    pub kind: String,
    /// The file of the source site.
    pub path: String,
    /// For an inheritance edge: the class symbol.
    pub source: Option<String>,
    /// The span of the edge: the supertype name, or the whole link.
    pub span: (u32, u32),
    /// The span of the reference that names the target. It is `None` when the edge has none.
    pub reference_span: Option<(u32, u32)>,
    /// The span of the reference that names the anchor of a link, such as the heading of `[[t#S]]`.
    pub anchor_span: Option<(u32, u32)>,
    /// The kind of link in the language of the pack, such as `wikilink`.
    pub link_kind: Option<String>,
    pub label: Option<String>,
    /// For a link: `resolved`, `missing`, `ambiguous`, or `skipped-target`.
    pub state: Option<String>,
    /// For a link: `resolved`, `missing`, or `none`.
    pub anchor_state: Option<String>,
}

/// A support file that the run read: a manifest, or a configuration file that a pack names.
/// The file shapes the facts, and no document holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisInput {
    /// The path below the project root, or the virtual path of a file in a shard. A file that
    /// lies outside the root has its full path here.
    pub path: String,
    /// Where the run read a file that lies outside the project root.
    pub real_path: Option<String>,
    /// The SHA-256 of the bytes at the start of the run. `None` when the file did not exist.
    pub sha256: Option<String>,
}

/// What the pipeline captures for a snapshot.
#[derive(Default)]
pub(crate) struct Capture {
    pub references: Vec<AnalysisReference>,
    pub edges: Vec<AnalysisEdge>,
}

impl Capture {
    /// Add the facts that a later part of the run captured.
    pub(crate) fn absorb(&mut self, other: Capture) {
        self.references.extend(other.references);
        self.edges.extend(other.edges);
    }
}

/// A file that the run accepted and did not index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisFile {
    pub path: String,
    /// The id of the language pack that accepts the file, when one pack does.
    pub pack: Option<String>,
    /// Where the run read a file that lies outside the project root.
    pub real_path: Option<String>,
    /// `skipped`, `failed`, or `shadowed`. It follows from `reason`: see [`file_status`].
    pub status: String,
    /// The code of the diagnostic that decided the status.
    pub reason: String,
    /// The SHA-256 of the bytes that the run read, when it read them.
    pub sha256: Option<String>,
}

/// The status of a file that the run did not index, from the code that decided it.
///
/// - `shadowed`: another file shadows it, so no import reaches it. This is legal Python.
/// - `failed`: Scippy accepted the file and an operation failed.
/// - `skipped`: Scippy does not accept the file.
pub fn file_status(reason: &str) -> &'static str {
    match reason {
        "shadowed-file" => "shadowed",
        "unreadable-file" | "syntax-error" | "bind-error" => "failed",
        _ => "skipped",
    }
}

/// The facts and diagnostics of one completed indexing run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisSnapshot {
    pub documents: Vec<AnalysisDocument>,
    /// The accepted files that the run did not index, sorted by path. A file here can still have
    /// a document, as a note that the run could not read has a document with no facts but its
    /// module.
    #[serde(default)]
    pub lost_files: Vec<AnalysisFile>,
    pub references: Vec<AnalysisReference>,
    /// The inheritance edges, and the links and embeds of native packs, sorted.
    #[serde(default)]
    pub edges: Vec<AnalysisEdge>,
    pub external_symbols: Vec<AnalysisSymbol>,
    pub diagnostics: Vec<AnalysisDiagnostic>,
    /// False when the run lost input: `lost_input` has a record. The function
    /// [`crate::input_complete`] decides it. A shadowed file does not change it. A bounded search
    /// does not change it: see `analysis_exact`.
    pub input_complete: bool,
    /// The input that the run lost, sorted. It holds a record for each file with the status
    /// `skipped` or `failed`, a record from each producer that lost input without a file row,
    /// and a `Run` record with the reason `unclassified-error` for each error diagnostic that
    /// no other record explains.
    #[serde(default)]
    pub lost_input: Vec<InputLoss>,
    /// False when a reference search stopped at a limit. A reference with the outcome `Bounded`
    /// has no target. A resolved reference with a limit keeps the nearest binding.
    /// This field does not depend on `input_complete`.
    pub analysis_exact: bool,
    /// The count of references whose search stopped at a limit. It counts both kinds.
    #[serde(default)]
    pub bounded_references: usize,
    /// The SCIP index from the same run.
    pub scip: Vec<u8>,
    /// The version of the tool that made the run.
    #[serde(default)]
    pub tool_version: String,
    /// The canonical absolute path of the project root.
    #[serde(default)]
    pub project_root: String,
    /// The virtual folders of the extra roots, sorted. A links-only run lists them too, but it
    /// resolves no shard.
    #[serde(default)]
    pub shards: Vec<String>,
    /// The settings of the run that change the analysis: the input limits, the resolve limits,
    /// and the package overrides. It is text with a fixed order.
    #[serde(default)]
    pub options: String,
    /// Which roots the run read. The revision records it in two columns.
    #[serde(default)]
    pub root_mode: RootMode,
    /// The support files that the run read, sorted by path. Each one is part of the input.
    #[serde(default)]
    pub support_inputs: Vec<AnalysisInput>,
}

/// What the pipeline knows about a run, beyond the facts.
pub(crate) struct RunContext {
    pub project_root: String,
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

/// The SHA-256 of `bytes` as lowercase hex.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// The losses of a run: one for each lost file that is not shadowed, the records of the
/// producers, and the fallback for an error diagnostic that no record explains.
///
/// A record explains a diagnostic when it has the code of the diagnostic as its reason and the
/// path of the diagnostic as its path. A diagnostic with no path needs a `Run` record.
fn lost_input(lost_files: &[AnalysisFile], report: &IndexReport) -> Vec<InputLoss> {
    let mut losses: Vec<InputLoss> = lost_files
        .iter()
        .filter(|f| f.status != "shadowed")
        .map(|f| InputLoss::at_text(&f.path, &f.reason))
        .chain(report.losses.iter().cloned())
        .collect();
    let unexplained: Vec<InputLoss> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == crate::Severity::Error)
        .filter(|d| {
            !losses
                .iter()
                .any(|l| l.reason == d.code && l.path() == d.file.as_deref())
        })
        .map(|_| InputLoss::run(UNCLASSIFIED_ERROR))
        .collect();
    losses.extend(unexplained);
    losses.sort();
    losses.dedup();
    losses
}

impl AnalysisSnapshot {
    pub(crate) fn new(
        data: &IndexData,
        capture: Capture,
        report: &IndexReport,
        context: RunContext,
    ) -> Result<Self, ScippyError> {
        let mut stages = crate::pipeline::StageLog::new();
        let mark = stages.start();
        let stale: std::collections::HashSet<&str> =
            report.stale_files.iter().map(String::as_str).collect();
        let documents = data
            .documents
            .iter()
            .map(|d| {
                // A stub document has no language and no text.
                let stub = d.language.is_empty();
                let file = context.files.get(d.path.as_str());
                AnalysisDocument {
                    path: d.path.as_str().to_owned(),
                    language: d.language.clone(),
                    pack: file.map(|f| f.0.clone()),
                    identity: context
                        .identities
                        .get(d.path.as_str())
                        .copied()
                        .unwrap_or_default(),
                    real_path: file
                        .and_then(|f| f.1.clone())
                        .or_else(|| context.link_targets.get(d.path.as_str()).cloned()),
                    sha256: (!stub).then(|| sha256_hex(d.source.as_bytes())),
                    source: d.source.to_string(),
                    stale: stale.contains(d.path.as_str()),
                    occurrences: d
                        .occurrences
                        .iter()
                        .map(|o| AnalysisOccurrence {
                            start: o.start_byte,
                            end: o.end_byte,
                            symbol: o.symbol.as_str().to_owned(),
                            role: match o.role {
                                Role::Reference => "reference",
                                Role::Definition => "definition",
                                Role::Import => "import",
                                Role::ReadAccess => "read",
                            }
                            .to_owned(),
                        })
                        .collect(),
                    symbols: d.symbols.iter().map(symbol_info).collect(),
                    sites: d.sites.clone(),
                }
            })
            .collect();
        stages.add("documents", mark);
        let mark = stages.start();
        let Capture {
            mut references,
            mut edges,
        } = capture;
        references.sort_by(|a, b| (&a.path, a.start, a.end).cmp(&(&b.path, b.start, b.end)));
        edges.sort_by(|a, b| {
            (&a.path, a.span, &a.kind, &a.source).cmp(&(&b.path, b.span, &b.kind, &b.source))
        });
        let bounded_references = references.iter().filter(|r| r.is_inexact()).count();
        let lost_files: Vec<AnalysisFile> = report
            .lost_files
            .iter()
            .map(|l| AnalysisFile {
                path: l.path.clone(),
                pack: l.pack.clone(),
                real_path: l.real_path.clone(),
                status: file_status(l.reason).to_owned(),
                reason: l.reason.to_owned(),
                sha256: l.sha256.clone(),
            })
            .collect();
        let lost_input = lost_input(&lost_files, report);
        let input_complete = crate::loss::input_complete(&lost_input);
        stages.add("sort_and_flags", mark);
        let mark = stages.start();
        let scip = emit::encode(data.clone())?;
        stages.add("encode_scip", mark);
        stages.print("snapshot");
        Ok(Self {
            documents,
            lost_files,
            references,
            edges,
            external_symbols: data.external_symbols.iter().map(symbol_info).collect(),
            diagnostics: report
                .diagnostics
                .iter()
                .map(|d| AnalysisDiagnostic {
                    severity: format!("{:?}", d.severity),
                    stage: format!("{:?}", d.stage),
                    file: d.file.clone(),
                    range: d.range,
                    code: d.code.to_owned(),
                    message: d.message.clone(),
                })
                .collect(),
            input_complete,
            lost_input,
            analysis_exact: bounded_references == 0,
            bounded_references,
            scip,
            tool_version: env!("CARGO_PKG_VERSION").to_owned(),
            project_root: context.project_root,
            shards: context.shards,
            options: context.options,
            root_mode: context.root_mode,
            support_inputs: context.support_inputs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(outcome: ReferenceOutcome) -> AnalysisReference {
        AnalysisReference {
            path: "a.py".into(),
            start: 0,
            end: 1,
            outcome,
            kind: None,
        }
    }

    fn resolved(limit: Option<Bound>) -> ReferenceOutcome {
        ReferenceOutcome::Resolved {
            target: "s".into(),
            limit,
        }
    }

    #[test]
    fn a_bounded_search_makes_the_reference_inexact() {
        let bounded = reference(ReferenceOutcome::Bounded { bound: Bound::Work });
        let kept = reference(resolved(Some(Bound::Work)));
        let exact = reference(resolved(None));
        let union = reference(ReferenceOutcome::Ambiguous {
            candidates: vec!["a".into(), "b".into()],
            kind: AmbiguityKind::Union,
        });
        assert!(bounded.is_inexact());
        assert!(kept.is_inexact());
        assert!(!exact.is_inexact());
        assert!(!union.is_inexact());
    }

    #[test]
    fn the_enums_keep_their_stable_text_in_json() {
        let mut r = reference(resolved(Some(Bound::QueueLength)));
        r.kind = Some(ReferenceKind::Keyword);
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains(r#""limit":"queue-length""#), "{json}");
        assert!(json.contains(r#""kind":"keyword""#), "{json}");
        let back: AnalysisReference = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
        let unknown = json.replace("queue-length", "no-such-bound");
        assert!(serde_json::from_str::<AnalysisReference>(&unknown).is_err());
        let union = reference(ReferenceOutcome::Ambiguous {
            candidates: vec!["a".into()],
            kind: AmbiguityKind::Union,
        });
        let json = serde_json::to_string(&union).unwrap();
        assert!(json.contains(r#""kind":"union""#), "{json}");
    }

    #[test]
    fn the_hash_is_lowercase_hex_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
