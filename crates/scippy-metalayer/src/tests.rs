use std::path::Path;

use rusqlite::Connection;
use scippy_core::{
    AmbiguityKind, AnalysisDiagnostic, AnalysisDocument, AnalysisEdge, AnalysisFile,
    AnalysisOccurrence, AnalysisReference, AnalysisResult, AnalysisSymbol, Candidates, DeclKind,
    InputLoss, LossReason, ProjectRelativePath, ReferenceOutcome, Role, ScippyError, Severity,
    Stage, SymbolId, SymbolKind,
};

use crate::publish::sha256_hex;
use crate::schema::{APPLICATION_ID, SCHEMA_VERSION};
use crate::*;

/// The symbol with this text. A test names a valid SCIP symbol.
pub(crate) fn sym(text: &str) -> SymbolId {
    SymbolId::parse(text).expect("a valid symbol")
}

/// The role with this code.
pub(crate) fn role(code: &str) -> Role {
    [
        Role::Reference,
        Role::Definition,
        Role::Import,
        Role::ReadAccess,
    ]
    .into_iter()
    .find(|r| r.code() == code)
    .expect("a known role")
}

/// The declaration kind with this code.
pub(crate) fn decl_kind_of(code: &str) -> DeclKind {
    [
        DeclKind::Class,
        DeclKind::Function,
        DeclKind::Variable,
        DeclKind::Field,
        DeclKind::Module,
    ]
    .into_iter()
    .find(|k| k.code() == code)
    .expect("a known declaration kind")
}

/// The symbol kind with this name.
pub(crate) fn kind_of(name: &str) -> SymbolKind {
    SymbolKind::ALL
        .into_iter()
        .find(|k| k.name() == name)
        .expect("a known symbol kind")
}

/// The document path with this text.
pub(crate) fn path_of(text: &str) -> ProjectRelativePath {
    ProjectRelativePath::new(text).expect("a valid path")
}

fn symbol(name: &str) -> AnalysisSymbol {
    AnalysisSymbol {
        symbol: sym(name),
        kind: SymbolKind::Function,
        display_name: name.into(),
        implements: Vec::new(),
        references: Vec::new(),
        decl: None,
    }
}

fn occurrence(start: u32, end: u32, symbol: &str, role: &str) -> AnalysisOccurrence {
    AnalysisOccurrence {
        start,
        end,
        symbol: sym(symbol),
        role: self::role(role),
    }
}

fn document(path: &str, source: &str) -> AnalysisDocument {
    AnalysisDocument {
        path: path_of(path),
        language: "Python".into(),
        pack: Some("python".into()),
        identity: scippy_core::IdentityFamily::Code,
        real_path: None,
        sha256: Some(sha256_hex(source.as_bytes())),
        source: source.into(),
        stale: false,
        occurrences: Vec::new(),
        symbols: Vec::new(),
        sites: Vec::new(),
    }
}

/// The loss reason with this code. A test names a real reason.
pub(crate) fn reason_of(code: &str) -> LossReason {
    LossReason::from_code(code).expect("a known loss reason")
}

fn lost(path: &str, reason: &str) -> AnalysisFile {
    AnalysisFile {
        path: path.into(),
        pack: Some("python".into()),
        real_path: None,
        status: reason_of(reason).file_status().into(),
        reason: reason.into(),
        sha256: None,
    }
}

fn reference(path: &str, start: u32, end: u32, outcome: ReferenceOutcome) -> AnalysisReference {
    AnalysisReference {
        path: path.into(),
        start,
        end,
        outcome,
        kind: None,
    }
}

fn resolved(target: &str) -> ReferenceOutcome {
    ReferenceOutcome::Resolved {
        target: target.into(),
        limit: None,
    }
}

fn kept(target: &str, bound: KeptBound) -> ReferenceOutcome {
    ReferenceOutcome::Resolved {
        target: target.into(),
        limit: Some(bound),
    }
}

fn unresolved(reason: &str) -> ReferenceOutcome {
    ReferenceOutcome::Unresolved {
        reason: reason.into(),
    }
}

fn ambiguous(candidates: &[&str], kind: AmbiguityKind) -> ReferenceOutcome {
    ReferenceOutcome::Ambiguous {
        candidates: Candidates::new(candidates.iter().map(|c| (*c).into()).collect())
            .expect("two candidates or more"),
        kind,
        unordered: false,
    }
}

fn empty() -> AnalysisResult {
    AnalysisResult::synthetic()
}

/// One document and one reference to `target`.
fn snapshot(target: &str) -> AnalysisResult {
    let mut s = empty();
    *s.documents_mut() = vec![document("a.py", "x = 1\n")];
    *s.references_mut() = vec![reference("a.py", 0, 1, resolved(target))];
    s
}

/// Give the snapshot the losses that the result constructor gives: one for each lost file that
/// is not shadowed. The snapshot is complete when it has none.
pub(crate) fn derive_losses(s: &mut AnalysisResult) {
    let losses: Vec<InputLoss> = s
        .lost_files()
        .iter()
        .filter(|f| f.status != "shadowed")
        .map(|f| InputLoss::at_text(&f.path, reason_of(&f.reason)))
        .collect();
    *s.lost_input_mut() = losses;
}

pub(crate) fn layer(dir: &Path) -> Metalayer {
    Metalayer::open(dir.join("layer.sqlite")).unwrap()
}

/// The SCIP bytes that `publish` gives a result. A synthetic result has a thin encoding, so the
/// test seam `set_scip` fixes the bytes, and a test can change them on their own.
pub(crate) const SCIP: &[u8] = b"scip";

pub(crate) fn publish(layer: &mut Metalayer, s: &AnalysisResult) -> i64 {
    publish_with(layer, s, SCIP)
}

pub(crate) fn publish_with(layer: &mut Metalayer, s: &AnalysisResult, scip: &[u8]) -> i64 {
    let mut s = s.clone();
    s.set_scip(scip);
    layer
        .publish(&s, &PublishOptions::default())
        .unwrap()
        .revision
}

fn count(layer: &Metalayer, table: &str) -> i64 {
    layer
        .db
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

/// A fixture with a local symbol, a definition site, an import, and a limited reference.
pub(crate) fn rich() -> AnalysisResult {
    let mut s = empty();
    let mut a = document("a.py", "def f(): pass\nf()\nlocal\nimp\n");
    a.symbols = vec![symbol("g . . . f()."), symbol("local 0")];
    a.occurrences = vec![
        occurrence(4, 5, "g . . . f().", "definition"),
        occurrence(14, 15, "g . . . f().", "reference"),
        occurrence(16, 21, "local 0", "reference"),
        occurrence(22, 25, "g . . . ext.", "import"),
    ];
    let mut b = document("b.py", "x = 1\n");
    b.symbols = vec![symbol("local 0")];
    b.occurrences = vec![occurrence(0, 1, "local 0", "reference")];
    *s.documents_mut() = vec![a, b];
    *s.external_symbols_mut() = vec![symbol("g . . . ext.")];
    let limited = reference("a.py", 30, 31, kept("g . . . f().", KeptBound::Work));
    *s.references_mut() = vec![
        // A write at the definition site resolves to its own declaration.
        reference("a.py", 4, 5, resolved("g . . . f().")),
        reference("a.py", 14, 15, resolved("g . . . f().")),
        reference("a.py", 16, 21, resolved("local 0")),
        reference("a.py", 22, 25, resolved("g . . . ext.")),
        limited,
        reference("a.py", 40, 41, unresolved("no-path")),
        reference(
            "a.py",
            42,
            43,
            ReferenceOutcome::Bounded { bound: Bound::Work },
        ),
        reference(
            "a.py",
            44,
            45,
            ambiguous(
                &["g . . . z.", "g . . . ext.", "g . . . z."],
                AmbiguityKind::Competing,
            ),
        ),
        reference("b.py", 0, 1, resolved("local 0")),
    ];
    s
}

#[test]
fn the_relation_drops_local_targets_and_definition_sites() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &rich());
    let view = layer.view().unwrap().unwrap();
    let rows = view.relations(RelationQuery::default()).unwrap();
    let flat: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.path.as_str(),
                r.target.symbol.symbol.as_str(),
                r.kind,
                r.supports,
                r.limited,
            )
        })
        .collect();
    // The same-file global target stays. The use at 14 and the limited use at 30 count.
    // The definition at 4 and the local targets do not.
    assert_eq!(
        flat,
        vec![
            ("a.py", "g . . . ext.", RelationKind::Import, 1, 0),
            ("a.py", "g . . . f().", RelationKind::Use, 2, 1),
        ]
    );
}

/// A union: the index has one occurrence for each candidate at one range, and the reference
/// stays ambiguous with both candidates. SCIP allows several occurrences at one range.
fn union() -> AnalysisResult {
    let mut s = empty();
    let mut a = document("a.py", "e.items\n");
    a.symbols = vec![symbol("g . . . A#items."), symbol("g . . . B#items.")];
    a.occurrences = vec![
        // The order of the occurrences does not matter. The store sorts them by symbol.
        occurrence(2, 7, "g . . . B#items.", "reference"),
        occurrence(2, 7, "g . . . A#items.", "reference"),
    ];
    *s.documents_mut() = vec![a];
    *s.references_mut() = vec![reference(
        "a.py",
        2,
        7,
        ambiguous(
            &["g . . . A#items.", "g . . . B#items."],
            AmbiguityKind::Union,
        ),
    )];
    s
}

#[test]
fn a_union_stores_one_occurrence_for_each_candidate_and_one_ambiguous_reference() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &union());
    let view = layer.view().unwrap().unwrap();
    // Go to definition: every occurrence at the range names one candidate.
    let at_range: Vec<_> = view
        .occurrences("a.py")
        .unwrap()
        .into_iter()
        .filter(|o| o.span == (2, 7))
        .map(|o| (o.symbol.symbol, o.role))
        .collect();
    assert_eq!(
        at_range,
        vec![
            ("g . . . A#items.".to_owned(), OccurrenceRole::Reference),
            ("g . . . B#items.".to_owned(), OccurrenceRole::Reference)
        ]
    );
    // The reference at the range is one row with both candidates.
    let reference = view.references_at("a.py", (2, 7)).unwrap().unwrap();
    assert_eq!(
        reference.outcome,
        StoredOutcome::Ambiguous {
            candidates: Candidates::new(vec![
                SymbolRef::global("g . . . A#items."),
                SymbolRef::global("g . . . B#items.")
            ])
            .unwrap(),
            kind: AmbiguityKind::Union,
            unordered: false,
        }
    );
    // Find references: the site is listed for each candidate, and for no other symbol.
    for name in ["g . . . A#items.", "g . . . B#items."] {
        let sites = view
            .ambiguous_with("a.py", &SymbolRef::global(name))
            .unwrap();
        assert_eq!(sites.iter().map(|r| r.span).collect::<Vec<_>>(), [(2, 7)]);
    }
    assert!(
        view.ambiguous_with("a.py", &SymbolRef::global("g . . . C#items."))
            .unwrap()
            .is_empty()
    );
    // No file depends on a candidate yet: the site is only a maybe.
    assert!(view.relations(RelationQuery::default()).unwrap().is_empty());
}

#[test]
fn a_limited_reference_counts_and_shows_in_the_relation_and_its_supports() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &rich());
    let view = layer.view().unwrap().unwrap();
    let supports = view
        .supports("a.py", &SymbolRef::global("g . . . f()."))
        .unwrap();
    assert_eq!(
        supports
            .iter()
            .map(|s| (s.span, s.limited))
            .collect::<Vec<_>>(),
        vec![((14, 15), None), ((30, 31), Some(KeptBound::Work))]
    );
    assert!(!view.revision().analysis_exact);
    assert!(view.revision().input_complete);
}

#[test]
fn a_local_symbol_in_two_files_stays_two_symbols() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &rich());
    assert_eq!(
        layer
            .db
            .query_row(
                "SELECT count(*) FROM symbol WHERE symbol = 'local 0'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    let view = layer.view().unwrap().unwrap();
    let a = view.occurrences("a.py").unwrap();
    let b = view.occurrences("b.py").unwrap();
    assert!(
        a.iter()
            .any(|o| o.symbol == SymbolRef::local("local 0", "a.py"))
    );
    assert_eq!(b[0].symbol, SymbolRef::local("local 0", "b.py"));
    let references = view
        .references(ReferenceQuery {
            path: Some("b.py".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        references[0].outcome,
        StoredOutcome::Resolved {
            target: SymbolRef::local("local 0", "b.py"),
            limit: None
        }
    );
}

#[test]
fn the_rows_equal_the_snapshot_and_hold_no_dangling_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let s = rich();
    publish(&mut layer, &s);
    assert_eq!(count(&layer, "file"), s.documents().len() as i64);
    assert_eq!(count(&layer, "reference"), s.references().len() as i64);
    assert_eq!(
        count(&layer, "occurrence"),
        s.documents()
            .iter()
            .map(|d| d.occurrences.len())
            .sum::<usize>() as i64
    );
    // Two candidates: the duplicate candidate collapses.
    assert_eq!(count(&layer, "reference_candidate"), 2);
    assert_eq!(count(&layer, "diagnostic"), 0);
    let violations: i64 = layer
        .db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
    let view = layer.view().unwrap().unwrap();
    let candidates: Vec<_> = view
        .references(ReferenceQuery {
            outcome: Some(OutcomeKind::Ambiguous),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        candidates[0].outcome,
        StoredOutcome::Ambiguous {
            candidates: Candidates::new(vec![
                SymbolRef::global("g . . . ext."),
                SymbolRef::global("g . . . z.")
            ])
            .unwrap(),
            kind: AmbiguityKind::Competing,
            unordered: false,
        }
    );
}

#[test]
fn a_declaration_edge_keeps_its_source_and_target() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = empty();
    let mut a = document("a.py", "class B: pass\nclass C(B): pass\n");
    let mut child = symbol("g . . . C#m().");
    child.implements = vec![sym("g . . . B#m().")];
    child.references = vec![sym("g . . . alias.")];
    a.symbols = vec![symbol("g . . . B#m()."), child, symbol("g . . . alias.")];
    *s.documents_mut() = vec![a];
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    let edges = view.edges(Some(EdgeKind::Override)).unwrap();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].source, Some(SymbolRef::global("g . . . C#m().")));
    assert_eq!(edges[0].target, Some(SymbolRef::global("g . . . B#m().")));
    assert_eq!(view.edges(Some(EdgeKind::Alias)).unwrap().len(), 1);
    assert_eq!(view.edges(None).unwrap().len(), 2);
}

#[test]
fn diagnostics_keep_their_codes_and_spans() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    *s.diagnostics_mut() = vec![
        AnalysisDiagnostic {
            severity: Severity::Warning,
            stage: Stage::Parse,
            file: Some("a.py".into()),
            range: Some((1, 2)),
            code: "repaired-syntax".into(),
            message: "m".into(),
        },
        AnalysisDiagnostic {
            severity: Severity::Info,
            stage: Stage::Discover,
            file: None,
            range: None,
            code: "other".into(),
            message: "n".into(),
        },
    ];
    publish(&mut layer, &s);
    let diagnostics = layer.view().unwrap().unwrap().diagnostics().unwrap();
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0].severity, "warning");
    assert_eq!(diagnostics[0].span, Some((1, 2)));
    assert_eq!(diagnostics[1].path, None);
}

#[test]
fn a_bounded_search_publishes_and_keeps_its_marks() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("s");
    s.references_mut()
        .push(reference("a.py", 2, 3, kept("s", KeptBound::Work)));
    s.references_mut().push(reference(
        "a.py",
        4,
        5,
        ReferenceOutcome::Bounded {
            bound: Bound::QueueLength,
        },
    ));
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    let all = view.references(ReferenceQuery::default()).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(
        all[1].outcome,
        StoredOutcome::Resolved {
            target: SymbolRef::global("s"),
            limit: Some(KeptBound::Work)
        }
    );
    assert_eq!(
        all[2].outcome,
        StoredOutcome::Bounded {
            bound: Bound::QueueLength
        }
    );
    let rows = view.relations(RelationQuery::default()).unwrap();
    assert_eq!((rows[0].supports, rows[0].limited), (2, 1));
}

#[test]
fn a_failed_file_publishes_and_the_input_is_incomplete() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("s");
    *s.lost_files_mut() = vec![lost("bad.py", "syntax-error")];
    derive_losses(&mut s);
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    assert!(!view.revision().input_complete);
    assert!(!view.revision().strict);
    let failed = view.files(Some(FileStatus::Failed)).unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].path, "bad.py");
    assert_eq!(failed[0].reason.as_deref(), Some("syntax-error"));
    assert_eq!(failed[0].sha256, None);
    let all: Vec<_> = view
        .files(None)
        .unwrap()
        .into_iter()
        .map(|f| (f.path, f.status))
        .collect();
    assert_eq!(
        all,
        vec![
            ("a.py".to_string(), FileStatus::Indexed),
            ("bad.py".to_string(), FileStatus::Failed)
        ]
    );
}

#[test]
fn a_skipped_file_makes_the_input_incomplete_and_a_shadowed_file_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut shadowed = snapshot("s");
    *shadowed.lost_files_mut() = vec![lost("a/__init__.py", "shadowed-file")];
    publish(&mut layer, &shadowed);
    let view = layer.view().unwrap().unwrap();
    assert!(view.revision().input_complete);
    let rows = view.files(Some(FileStatus::Shadowed)).unwrap();
    assert_eq!(rows[0].reason.as_deref(), Some("shadowed-file"));
    drop(view);
    let mut skipped = snapshot("s");
    *skipped.lost_files_mut() = vec![lost("link.py", "symlink-skipped")];
    derive_losses(&mut skipped);
    publish(&mut layer, &skipped);
    let view = layer.view().unwrap().unwrap();
    assert!(!view.revision().input_complete);
    assert_eq!(view.files(Some(FileStatus::Skipped)).unwrap().len(), 1);
}

#[test]
fn the_flags_follow_the_content() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    // A loss with no file row makes the input incomplete.
    let mut lossy = snapshot("s");
    *lossy.lost_input_mut() = vec![InputLoss::at_text(
        "pyproject.toml",
        LossReason::ManifestError,
    )];
    assert!(!lossy.input_complete());
    assert!(lossy.analysis_exact());
    publish(&mut layer, &lossy);
    let info = layer.view().unwrap().unwrap().revision().clone();
    assert!(!info.input_complete && info.analysis_exact);
    // A bounded reference makes the analysis inexact. It does not touch completeness.
    let mut bounded = snapshot("s");
    *bounded.references_mut() = vec![reference(
        "a.py",
        0,
        1,
        ReferenceOutcome::Bounded { bound: Bound::Work },
    )];
    assert!(bounded.input_complete());
    assert!(!bounded.analysis_exact());
    assert_eq!(bounded.bounded_references(), 1);
    publish(&mut layer, &bounded);
    let info = layer.view().unwrap().unwrap().revision().clone();
    assert!(info.input_complete && !info.analysis_exact);
}

#[test]
fn an_unordered_reference_makes_the_analysis_inexact_and_a_competing_one_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let both = |unordered: bool| ReferenceOutcome::Ambiguous {
        candidates: Candidates::new(vec!["g . . . A#m().".into(), "g . . . B#m().".into()])
            .unwrap(),
        kind: AmbiguityKind::Competing,
        unordered,
    };
    let mut competing = snapshot("s");
    *competing.references_mut() = vec![reference("a.py", 0, 1, both(false))];
    assert!(competing.analysis_exact());
    publish(&mut layer, &competing);
    assert!(layer.view().unwrap().unwrap().revision().analysis_exact);
    let mut unordered = snapshot("s");
    *unordered.references_mut() = vec![reference("a.py", 0, 1, both(true))];
    assert!(!unordered.analysis_exact());
    // The run has no bound: the cause is the failed order.
    assert_eq!(unordered.bounded_references(), 0);
    publish(&mut layer, &unordered);
    let view = layer.view().unwrap().unwrap();
    assert!(view.revision().input_complete && !view.revision().analysis_exact);
    let stored = view.references_at("a.py", (0, 1)).unwrap().unwrap();
    assert!(matches!(
        stored.outcome,
        StoredOutcome::Ambiguous {
            kind: AmbiguityKind::Competing,
            unordered: true,
            ..
        }
    ));
}

#[test]
fn a_lost_file_keeps_the_facts_of_its_document() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = empty();
    let mut note = document("note.md", "");
    note.language = "Markdown".into();
    note.pack = Some("loci".into());
    note.symbols = vec![symbol("g . . . note.")];
    note.occurrences = vec![occurrence(0, 0, "g . . . note.", "definition")];
    *s.documents_mut() = vec![note];
    let mut row = lost("note.md", "invalid-utf8");
    row.pack = Some("loci".into());
    *s.lost_files_mut() = vec![row];
    derive_losses(&mut s);
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    let files = view.files(None).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].status, FileStatus::Skipped);
    assert_eq!(files[0].sha256, None);
    assert_eq!(view.occurrences("note.md").unwrap().len(), 1);
}

#[test]
fn the_digest_covers_the_status_and_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let digest = |layer: &mut Metalayer, reason: &str| {
        let mut s = snapshot("a");
        *s.lost_files_mut() = vec![lost("x.py", reason)];
        derive_losses(&mut s);
        publish(layer, &s);
        layer
            .view()
            .unwrap()
            .unwrap()
            .revision()
            .input_digest
            .clone()
    };
    let shadowed = digest(&mut layer, "shadowed-file");
    let syntax = digest(&mut layer, "syntax-error");
    assert_ne!(shadowed, syntax);
    assert_ne!(syntax, digest(&mut layer, "bind-error"));
    assert_eq!(syntax, digest(&mut layer, "syntax-error"));
}

#[test]
fn a_failed_publication_keeps_the_previous_revision_and_relations() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    assert_eq!(publish(&mut layer, &snapshot("first")), 1);
    layer
        .db
        .execute_batch("CREATE TRIGGER reject_publish BEFORE INSERT ON file_reference BEGIN SELECT RAISE(ABORT, 'injected failure'); END;")
        .unwrap();
    assert!(
        layer
            .publish(&snapshot("second"), &PublishOptions::default())
            .is_err()
    );
    let view = layer.view().unwrap().unwrap();
    assert_eq!(view.revision().id, 1);
    let rows = view.relations(RelationQuery::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].target.symbol, SymbolRef::global("first"));
    let references = view.references(ReferenceQuery::default()).unwrap();
    assert_eq!(
        references[0].outcome,
        StoredOutcome::Resolved {
            target: SymbolRef::global("first"),
            limit: None
        }
    );
}

#[test]
fn a_revision_follows_the_highest_id_and_older_revisions_go() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &snapshot("a"));
    let published = layer
        .publish(
            &snapshot("b"),
            &PublishOptions {
                record_strict: true,
                replace_root_set: false,
            },
        )
        .unwrap();
    assert_eq!(published.revision, 2);
    assert_eq!(count(&layer, "revision"), 1);
    let view = layer.view().unwrap().unwrap();
    let info = view.revision();
    assert_eq!(info.id, 2);
    assert!(info.strict && info.input_complete && info.analysis_exact);
    assert_eq!(
        info.scip_sha256,
        sha256_hex(snapshot("b").scip_bytes().unwrap())
    );
    assert_eq!(info.scip_sha256, published.scip_sha256);
    assert_eq!(info.tool_version, "test");
    assert_eq!(info.input_digest.len(), 64);
}

#[test]
fn the_input_digest_follows_the_input_and_ignores_the_facts() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let digest = |layer: &mut Metalayer, s: &AnalysisResult| {
        publish(layer, s);
        layer
            .view()
            .unwrap()
            .unwrap()
            .revision()
            .input_digest
            .clone()
    };
    let first = digest(&mut layer, &snapshot("a"));
    assert_eq!(digest(&mut layer, &snapshot("b")), first);
    let mut other_options = snapshot("a");
    *other_options.options_mut() = "other".into();
    assert_ne!(digest(&mut layer, &other_options), first);
    let mut other_file = snapshot("a");
    other_file.documents_mut()[0] = document("a.py", "x = 2\n");
    assert_ne!(digest(&mut layer, &other_file), first);
}

#[test]
fn a_second_root_set_is_refused_and_the_flag_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &snapshot("a"));
    let mut other = snapshot("b");
    other.set_project_root("/other");
    match layer.publish(&other, &PublishOptions::default()) {
        Err(ScippyError::RootSetMismatch { stored, requested }) => {
            assert_eq!(
                (stored.as_str(), requested.as_str()),
                ("/project", "/other")
            );
        }
        other => panic!("expected a mismatch, got {other:?}"),
    }
    assert_eq!(layer.view().unwrap().unwrap().revision().id, 1);
    let replaced = layer
        .publish(
            &other,
            &PublishOptions {
                record_strict: false,
                replace_root_set: true,
            },
        )
        .unwrap();
    assert_eq!(replaced.revision, 2);
    let root = layer.view().unwrap().unwrap().root_set().unwrap();
    assert_eq!(root.project_root, "/other");
    assert_eq!(root.key, sha256_hex(b"/other"));
}

#[test]
fn a_shard_change_publishes_without_a_flag_and_rewrites_the_members() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("a");
    *s.shards_mut() = vec!["app".into(), "lib".into()];
    publish(&mut layer, &s);
    assert_eq!(
        layer.view().unwrap().unwrap().root_set().unwrap().shards,
        vec!["app", "lib"]
    );
    *s.shards_mut() = vec!["lib".into()];
    publish(&mut layer, &s);
    let root = layer.view().unwrap().unwrap().root_set().unwrap();
    assert_eq!(root.shards, vec!["lib"]);
    assert_eq!(root.key, sha256_hex(b"/project"));
    assert_eq!(count(&layer, "root_member"), 2);
}

/// First opens that race on one new file: each one switches the file to WAL mode.
#[test]
fn concurrent_first_opens_all_succeed() {
    use std::sync::{Arc, Barrier};
    for _ in 0..4 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layer.sqlite");
        let start = Arc::new(Barrier::new(6));
        let opens: Vec<_> = (0..6)
            .map(|_| {
                let (path, start) = (path.clone(), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    Metalayer::open(&path).map(drop)
                })
            })
            .collect();
        for open in opens {
            open.join().unwrap().unwrap();
        }
    }
}

#[test]
fn eight_concurrent_publishers_all_succeed_with_distinct_revisions() {
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    let mut layers: Vec<_> = (0..8).map(|_| Metalayer::open(&path).unwrap()).collect();
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = layers
        .drain(..)
        .enumerate()
        .map(|(i, mut layer)| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let s = snapshot(&format!("t{i}"));
                barrier.wait();
                layer
                    .publish(&s, &PublishOptions::default())
                    .map(|p| p.revision)
            })
        })
        .collect();
    let mut revisions: Vec<i64> = handles
        .into_iter()
        .map(|h| h.join().unwrap().unwrap())
        .collect();
    revisions.sort_unstable();
    assert_eq!(revisions, (1..=8).collect::<Vec<_>>());
}

#[test]
fn a_reader_sees_one_revision_while_a_writer_publishes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    let mut reader = Metalayer::open(&path).unwrap();
    let mut writer = Metalayer::open(&path).unwrap();
    let handle = std::thread::spawn(move || {
        for i in 0..100 {
            writer
                .publish(&snapshot(&format!("t{i}")), &PublishOptions::default())
                .unwrap();
        }
    });
    let mut last = 0;
    while last < 100 {
        let Some(view) = reader.view().unwrap() else {
            continue;
        };
        let expected = SymbolRef::global(format!("t{}", view.revision().id - 1));
        let references = view.references(ReferenceQuery::default()).unwrap();
        assert_eq!(
            references[0].outcome,
            StoredOutcome::Resolved {
                target: expected.clone(),
                limit: None
            }
        );
        let rows = view.relations(RelationQuery::default()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].target.symbol, expected);
        last = view.revision().id;
    }
    handle.join().unwrap();
}

#[test]
fn a_new_database_gets_the_application_id_and_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    drop(Metalayer::open(&path).unwrap());
    let db = Connection::open(&path).unwrap();
    let id: i32 = db
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .unwrap();
    let version: i32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!((id, version), (APPLICATION_ID, SCHEMA_VERSION));
}

#[test]
fn reopening_a_current_database_keeps_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    publish(&mut Metalayer::open(&path).unwrap(), &snapshot("a"));
    let mut layer = Metalayer::open(&path).unwrap();
    assert_eq!(layer.view().unwrap().unwrap().revision().id, 1);
}

fn open_error(path: &Path) -> String {
    match Metalayer::open(path) {
        Err(ScippyError::Storage(message)) => message,
        Err(other) => panic!("expected a storage error, got {other}"),
        Ok(_) => panic!("the open must fail"),
    }
}

#[test]
fn an_older_database_is_dropped_and_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    publish(&mut Metalayer::open(&path).unwrap(), &snapshot("a"));
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "DROP TABLE file_reference; CREATE TABLE file_reference (path TEXT, target TEXT);
             CREATE TABLE snapshot (id INTEGER PRIMARY KEY, revision INTEGER, value BLOB);
             PRAGMA user_version=2;",
        )
        .unwrap();
    let mut layer = Metalayer::open(&path).unwrap();
    assert!(layer.view().unwrap().is_none());
    let old: i64 = layer
        .db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'snapshot'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old, 0);
    let version: i32 = layer
        .db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    // The rebuilt database works.
    assert_eq!(publish(&mut layer, &snapshot("b")), 1);
}

#[test]
fn a_newer_database_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    publish(&mut Metalayer::open(&path).unwrap(), &snapshot("a"));
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version=99;")
        .unwrap();
    assert!(open_error(&path).contains("version 99"));
    let db = Connection::open(&path).unwrap();
    let version: i32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    let revisions: i64 = db
        .query_row("SELECT count(*) FROM revision", [], |r| r.get(0))
        .unwrap();
    assert_eq!((version, revisions), (99, 1));
}

#[test]
fn a_database_with_another_application_id_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA application_id=1234; PRAGMA user_version=1;")
        .unwrap();
    assert!(open_error(&path).contains("not a Scippy"));
}

#[test]
fn an_unversioned_database_with_tables_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE snapshot (id INTEGER PRIMARY KEY);")
        .unwrap();
    assert!(open_error(&path).contains("not a Scippy"));
}

#[test]
fn a_read_only_open_never_writes_or_rebuilds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    assert!(Metalayer::open_read_only(&path).is_err());
    assert!(!path.exists());
    publish(&mut Metalayer::open(&path).unwrap(), &snapshot("a"));
    let mut reader = Metalayer::open_read_only(&path).unwrap();
    assert_eq!(reader.view().unwrap().unwrap().revision().id, 1);
    assert!(
        reader
            .publish(&snapshot("b"), &PublishOptions::default())
            .is_err()
    );
    drop(reader);
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version=2;")
        .unwrap();
    assert!(Metalayer::open_read_only(&path).is_err());
    let db = Connection::open(&path).unwrap();
    let version: i32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2);
}

#[test]
fn the_source_is_verified_by_its_hash() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.py"), "x = 1\n").unwrap();
    let outside = dir.path().join("outside.py");
    std::fs::write(&outside, "y = 2\n").unwrap();
    let mut s = snapshot("t");
    let mut far = document("virtual/b.py", "y = 2\n");
    far.real_path = Some(outside.to_string_lossy().into_owned());
    s.documents_mut().push(far);
    let mut layer = layer(dir.path());
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    assert_eq!(
        view.source(&root, "a.py").unwrap(),
        Source::Verified("x = 1\n".into())
    );
    assert_eq!(
        view.source(&root, "virtual/b.py").unwrap(),
        Source::Verified("y = 2\n".into())
    );
    std::fs::write(root.join("a.py"), "x = 3\n").unwrap();
    assert_eq!(view.source(&root, "a.py").unwrap(), Source::Changed);
    std::fs::remove_file(root.join("a.py")).unwrap();
    assert_eq!(view.source(&root, "a.py").unwrap(), Source::Missing);
    assert!(view.source(&root, "unknown.py").is_err());
}

#[test]
fn a_reference_in_an_unknown_file_fails_the_publish() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    s.references_mut()
        .push(reference("missing.py", 0, 1, resolved("t")));
    assert!(layer.publish(&s, &PublishOptions::default()).is_err());
    assert!(layer.view().unwrap().is_none());
}

fn edge(kind: &str, path: &str, span: (u32, u32)) -> AnalysisEdge {
    AnalysisEdge {
        kind: kind.into(),
        path: path.into(),
        source: None,
        span,
        reference_span: Some(span),
        anchor_span: None,
        link_kind: None,
        label: None,
        state: None,
        anchor_state: None,
    }
}

/// A document of a native pack, with the module symbol and one heading.
fn note(path: &str) -> AnalysisDocument {
    let mut d = document(path, "# Heading\n");
    d.language = "Markdown".into();
    d.pack = Some("loci".into());
    d.symbols = vec![
        symbol(&format!("g . . . {path}/")),
        symbol(&format!("g . . . {path}/Heading.")),
    ];
    d.occurrences = vec![
        occurrence(0, 0, &format!("g . . . {path}/"), "definition"),
        occurrence(0, 9, &format!("g . . . {path}/Heading."), "definition"),
    ];
    d
}

fn link(span: (u32, u32), state: &str, anchor_state: &str) -> AnalysisEdge {
    AnalysisEdge {
        link_kind: Some("wikilink".into()),
        label: Some("label".into()),
        state: Some(state.into()),
        anchor_state: Some(anchor_state.into()),
        ..edge("link", "src.md", span)
    }
}

/// A source note with links of every state, and the target notes.
pub(crate) fn vault() -> AnalysisResult {
    let mut s = empty();
    let mut src = note("src.md");
    src.occurrences = vec![occurrence(0, 0, "g . . . src.md/", "definition")];
    src.symbols = vec![symbol("g . . . src.md/")];
    *s.documents_mut() = vec![src, note("t.md"), note("u.md")];
    let reference = |start, end, outcome| reference("src.md", start, end, outcome);
    *s.references_mut() = vec![
        // [[t#Heading]] at 10..22: the target part and the anchor part have a reference each.
        reference(12, 13, resolved("g . . . t.md/")),
        reference(14, 21, resolved("g . . . t.md/Heading.")),
        // [[t#Nope]] at 30..40: the anchor is missing. One reference over the whole link.
        reference(30, 40, resolved("g . . . t.md/")),
        // ![[u]] at 50..56: an embed with the read role.
        reference(50, 56, resolved("g . . . u.md/")),
        // [[both]] at 60..68: two candidates.
        reference(
            60,
            68,
            ambiguous(
                &["g . . . u.md/", "g . . . t.md/"],
                AmbiguityKind::Competing,
            ),
        ),
        // [[nothing]] at 70..80: no target.
        reference(70, 80, unresolved("no-declaration")),
        // [[#Own]] at 90..96: the anchor reference only.
        reference(91, 95, resolved("g . . . src.md/Own.")),
    ];
    let mut anchored = link((10, 22), "resolved", "resolved");
    anchored.reference_span = Some((12, 13));
    anchored.anchor_span = Some((14, 21));
    let mut own = link((90, 96), "resolved", "resolved");
    own.reference_span = None;
    own.anchor_span = Some((91, 95));
    let mut embed = edge("embed", "src.md", (50, 56));
    embed.link_kind = Some("embed".into());
    embed.state = Some("resolved".into());
    embed.anchor_state = Some("none".into());
    *s.edges_mut() = vec![
        anchored,
        link((30, 40), "resolved", "missing"),
        embed,
        link((60, 68), "ambiguous", "none"),
        link((70, 80), "missing", "none"),
        own,
    ];
    s
}

#[test]
fn a_link_edge_keeps_its_state_and_anchor_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &vault());
    let view = layer.view().unwrap().unwrap();
    let edges = view.edges(Some(EdgeKind::Link)).unwrap();
    let flat: Vec<_> = edges
        .iter()
        .map(|e| {
            (
                e.span,
                e.state.as_deref(),
                e.anchor_state.as_deref(),
                e.target.is_some(),
            )
        })
        .collect();
    assert_eq!(
        flat,
        vec![
            (Some((10, 22)), Some("resolved"), Some("resolved"), true),
            (Some((30, 40)), Some("resolved"), Some("missing"), true),
            (Some((60, 68)), Some("ambiguous"), Some("none"), false),
            (Some((70, 80)), Some("missing"), Some("none"), false),
            (Some((90, 96)), Some("resolved"), Some("resolved"), false),
        ]
    );
    assert_eq!(edges[0].link_kind.as_deref(), Some("wikilink"));
    assert_eq!(edges[0].label.as_deref(), Some("label"));
    assert_eq!(edges[0].target, Some(SymbolRef::global("g . . . t.md/")));
    let embeds = view.edges(Some(EdgeKind::Embed)).unwrap();
    assert_eq!(embeds.len(), 1);
    assert_eq!(embeds[0].target, Some(SymbolRef::global("g . . . u.md/")));
}

#[test]
fn an_ambiguous_link_has_its_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &vault());
    let view = layer.view().unwrap().unwrap();
    let edges = view.edges(Some(EdgeKind::Link)).unwrap();
    let ambiguous = edges.iter().find(|e| e.span == Some((60, 68))).unwrap();
    assert_eq!(
        ambiguous.candidates,
        vec![
            SymbolRef::global("g . . . t.md/"),
            SymbolRef::global("g . . . u.md/")
        ]
    );
    assert!(edges[0].candidates.is_empty());
}

#[test]
fn a_link_with_an_anchor_gives_one_edge_and_two_supports() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &vault());
    let view = layer.view().unwrap().unwrap();
    let anchored: Vec<_> = view
        .edges(Some(EdgeKind::Link))
        .unwrap()
        .into_iter()
        .filter(|e| e.span == Some((10, 22)))
        .collect();
    assert_eq!(anchored.len(), 1);
    let note = view
        .supports("src.md", &SymbolRef::global("g . . . t.md/"))
        .unwrap();
    let heading = view
        .supports("src.md", &SymbolRef::global("g . . . t.md/Heading."))
        .unwrap();
    assert_eq!(note.len(), 2);
    assert_eq!(note[0].span, (12, 13));
    assert_eq!(heading.len(), 1);
    assert_eq!(heading[0].span, (14, 21));
    assert!(
        note.iter()
            .chain(&heading)
            .all(|s| s.kind == RelationKind::Link)
    );
    // The embed is an embed support.
    let embed = view
        .supports("src.md", &SymbolRef::global("g . . . u.md/"))
        .unwrap();
    assert_eq!(embed[0].kind, RelationKind::Embed);
    // The relation counts by kind.
    let rows = view
        .relations(RelationQuery {
            path: Some("src.md".into()),
            kinds: vec![RelationKind::Link],
            ..Default::default()
        })
        .unwrap();
    let t = rows
        .iter()
        .find(|r| r.target.symbol.symbol == "g . . . t.md/")
        .unwrap();
    assert_eq!(t.supports, 2);
}

#[test]
fn the_import_edge_follows_the_import_reference() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &rich());
    let view = layer.view().unwrap().unwrap();
    let imports = view.edges(Some(EdgeKind::Import)).unwrap();
    assert_eq!(imports.len(), 1);
    assert_eq!(imports[0].path, "a.py");
    assert_eq!(imports[0].span, Some((22, 25)));
    assert_eq!(imports[0].target, Some(SymbolRef::global("g . . . ext.")));
    assert_eq!(imports[0].source, None);
}

#[test]
fn an_inheritance_edge_keeps_the_class_and_the_supertype() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = empty();
    let mut a = document(
        "a.py",
        "class A: pass\nclass B: pass\nclass C(A, B): pass\n",
    );
    a.symbols = vec![
        symbol("g . . . A#"),
        symbol("g . . . B#"),
        symbol("g . . . C#"),
    ];
    *s.documents_mut() = vec![a];
    *s.references_mut() = vec![
        reference("a.py", 36, 37, resolved("g . . . A#")),
        reference("a.py", 39, 40, resolved("g . . . B#")),
    ];
    for (span, _) in [((36, 37), "A"), ((39, 40), "B")] {
        let mut e = edge("inheritance", "a.py", span);
        e.source = Some("g . . . C#".into());
        s.edges_mut().push(e);
    }
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    let edges = view.edges(Some(EdgeKind::Inheritance)).unwrap();
    let flat: Vec<_> = edges
        .iter()
        .map(|e| {
            (
                e.source.clone().unwrap().symbol,
                e.target.clone().unwrap().symbol,
                e.span,
            )
        })
        .collect();
    assert_eq!(
        flat,
        vec![
            (
                "g . . . C#".to_string(),
                "g . . . A#".to_string(),
                Some((36, 37))
            ),
            (
                "g . . . C#".to_string(),
                "g . . . B#".to_string(),
                Some((39, 40))
            ),
        ]
    );
}

#[test]
fn an_edge_that_names_no_reference_fails_the_publish() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    *s.edges_mut() = vec![edge("inheritance", "a.py", (7, 8))];
    assert!(layer.publish(&s, &PublishOptions::default()).is_err());
    assert!(layer.view().unwrap().is_none());
}

#[test]
fn the_reference_kind_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    let all = [
        ReferenceKind::Plain,
        ReferenceKind::Member,
        ReferenceKind::Keyword,
    ];
    for (n, kind) in all.into_iter().enumerate() {
        let mut r = reference("a.py", 10 + n as u32, 11 + n as u32, resolved("t"));
        r.kind = Some(kind);
        s.references_mut().push(r);
    }
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    let kinds: Vec<_> = view
        .references(ReferenceQuery::default())
        .unwrap()
        .into_iter()
        .map(|r| r.kind)
        .collect();
    assert_eq!(
        kinds,
        vec![
            None,
            Some(ReferenceKind::Plain),
            Some(ReferenceKind::Member),
            Some(ReferenceKind::Keyword)
        ]
    );
}

#[test]
fn every_bound_round_trips_through_publish_and_view() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    // The limit of a resolved reference is a kept bound.
    let kept_bounds = [
        KeptBound::Work,
        KeptBound::QueueLength,
        KeptBound::ArenaCells,
    ];
    for (n, bound) in kept_bounds.into_iter().enumerate() {
        let r = reference("a.py", 10 + n as u32, 11 + n as u32, kept("t", bound));
        s.references_mut().push(r);
    }
    // A bounded reference has any bound. `Failed` belongs here, never to a resolved reference.
    let all = [
        Bound::Work,
        Bound::QueueLength,
        Bound::ArenaCells,
        Bound::Failed,
    ];
    for (n, bound) in all.into_iter().enumerate() {
        let r = reference(
            "a.py",
            100 + n as u32,
            101 + n as u32,
            ReferenceOutcome::Bounded { bound },
        );
        s.references_mut().push(r);
    }
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    let stored = view.references(ReferenceQuery::default()).unwrap();
    let limited: Vec<_> = stored
        .iter()
        .filter_map(|r| match &r.outcome {
            StoredOutcome::Resolved { limit, .. } => Some(*limit),
            _ => None,
        })
        .collect();
    assert_eq!(
        limited,
        vec![
            None,
            Some(KeptBound::Work),
            Some(KeptBound::QueueLength),
            Some(KeptBound::ArenaCells),
        ]
    );
    let bounded: Vec<_> = stored
        .iter()
        .filter_map(|r| match &r.outcome {
            StoredOutcome::Bounded { bound } => Some(*bound),
            _ => None,
        })
        .collect();
    assert_eq!(bounded, all.to_vec());
    let supports = view.supports("a.py", &SymbolRef::global("t")).unwrap();
    assert_eq!(
        supports
            .iter()
            .filter_map(|s| s.limited)
            .collect::<Vec<_>>(),
        kept_bounds.to_vec()
    );
}

#[test]
fn a_loss_reason_round_trips_and_an_unknown_stored_reason_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    *s.lost_files_mut() = vec![lost("bad.py", "syntax-error")];
    derive_losses(&mut s);
    s.lost_input_mut()
        .push(InputLoss::run(LossReason::NonUtf8Path));
    publish(&mut layer, &s);
    let stored = layer.view().unwrap().unwrap().lost_input().unwrap();
    assert_eq!(
        stored,
        [
            InputLoss::at_text("bad.py", LossReason::SyntaxError),
            InputLoss::run(LossReason::NonUtf8Path)
        ]
    );
    layer
        .db
        .execute("UPDATE lost_input SET reason = 'bogus'", [])
        .unwrap();
    let error = layer.view().unwrap().unwrap().lost_input().unwrap_err();
    assert!(error.to_string().contains("unknown loss reason"), "{error}");
}

#[test]
fn a_stored_invalid_outcome_is_rejected_on_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    s.references_mut()
        .push(reference("a.py", 10, 11, kept("t", KeptBound::Work)));
    s.references_mut().push(reference(
        "a.py",
        20,
        21,
        ambiguous(
            &["g . . . A#m().", "g . . . B#m()."],
            AmbiguityKind::Competing,
        ),
    ));
    publish(&mut layer, &s);
    // The schema allows `failed` in `limited`. The reader refuses it on a resolved reference.
    layer
        .db
        .execute(
            "UPDATE reference SET limited = 'failed' WHERE start = 10",
            [],
        )
        .unwrap();
    {
        let view = layer.view().unwrap().unwrap();
        let error = view.references(ReferenceQuery::default()).unwrap_err();
        assert!(error.to_string().contains("KeptBound"), "{error}");
    }
    layer
        .db
        .execute("UPDATE reference SET limited = NULL WHERE start = 10", [])
        .unwrap();
    {
        let view = layer.view().unwrap().unwrap();
        assert_eq!(view.references(ReferenceQuery::default()).unwrap().len(), 3);
    }
    // An ambiguous reference with one candidate left is refused too.
    layer
        .db
        .execute(
            "DELETE FROM reference_candidate WHERE ordinal = 1 AND reference_id IN
               (SELECT id FROM reference WHERE start = 20)",
            [],
        )
        .unwrap();
    let view = layer.view().unwrap().unwrap();
    let error = view.references(ReferenceQuery::default()).unwrap_err();
    assert!(error.to_string().contains("at least two"), "{error}");
}

#[test]
fn an_unknown_stored_bound_or_kind_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    let mut r = reference("a.py", 10, 11, kept("t", KeptBound::Work));
    r.kind = Some(ReferenceKind::Plain);
    s.references_mut().push(r);
    publish(&mut layer, &s);

    // The CHECK constraints refuse an unknown value.
    for column in ["limited", "kind"] {
        let sql = format!("UPDATE reference SET {column} = 'bogus' WHERE start = 10");
        assert!(layer.db.execute(&sql, []).is_err(), "{column}");
    }

    // A reader still refuses a value that got past the constraints.
    layer
        .db
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             UPDATE reference SET limited = 'bogus' WHERE start = 10;
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();
    let view = layer.view().unwrap().unwrap();
    let error = view.references(ReferenceQuery::default()).unwrap_err();
    assert!(error.to_string().contains("Bound"), "{error}");
    drop(view);
    layer
        .db
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             UPDATE reference SET limited = NULL, kind = 'bogus' WHERE start = 10;
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();
    let view = layer.view().unwrap().unwrap();
    let error = view.references(ReferenceQuery::default()).unwrap_err();
    assert!(error.to_string().contains("ReferenceKind"), "{error}");
}

#[test]
fn the_support_view_uses_the_edge_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let layer = layer(dir.path());
    let plan: Vec<String> = layer
        .db
        .prepare("EXPLAIN QUERY PLAN SELECT kind FROM support")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let plan = plan.join("\n");
    assert!(plan.contains("edge_reference"), "{plan}");
    assert!(plan.contains("edge_anchor"), "{plan}");
}

// ---- Integrity: the DDL hash, the foreign file, the support files ----

fn sha256_of(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

#[test]
fn the_ddl_hash_follows_the_version() {
    use crate::schema::{DDL, DDL_HISTORY};
    let versions: Vec<i32> = DDL_HISTORY.iter().map(|(v, _)| *v).collect();
    assert!(
        versions.windows(2).all(|w| w[0] < w[1]),
        "the versions in DDL_HISTORY must rise: {versions:?}"
    );
    let (last_version, last_hash) = DDL_HISTORY.last().copied().unwrap();
    assert_eq!(
        last_version, SCHEMA_VERSION,
        "the last entry of DDL_HISTORY must be SCHEMA_VERSION"
    );
    assert_eq!(
        sha256_of(DDL),
        last_hash,
        "DDL changed but SCHEMA_VERSION did not: raise SCHEMA_VERSION and add an entry \
         (new version, new hash) to DDL_HISTORY"
    );
}

/// The bytes of a file and the names of the files beside it.
fn snapshot_of_dir(path: &Path) -> (Vec<u8>, Vec<String>) {
    let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    (std::fs::read(path).unwrap(), names)
}

#[test]
fn a_foreign_file_is_refused_before_the_wal_mode_is_set() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foreign.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
        .unwrap();
    let before = snapshot_of_dir(&path);
    // Bytes 18 and 19 of the header are 1 in rollback mode and 2 in WAL mode.
    assert_eq!(before.0[18], 1);
    assert!(open_error(&path).contains("not a Scippy"));
    assert_eq!(snapshot_of_dir(&path), before);
    // A file with another application id gets the same care.
    let other = dir.path().join("other.sqlite");
    Connection::open(&other)
        .unwrap()
        .execute_batch("PRAGMA application_id=1234; PRAGMA user_version=1; CREATE TABLE t (x);")
        .unwrap();
    let before = snapshot_of_dir(&other);
    assert!(open_error(&other).contains("not a Scippy"));
    assert_eq!(snapshot_of_dir(&other), before);
}

fn input(path: &str, sha256: Option<&str>) -> scippy_core::AnalysisInput {
    scippy_core::AnalysisInput {
        path: path.into(),
        real_path: None,
        sha256: sha256.map(str::to_owned),
    }
}

fn digest_of(layer: &mut Metalayer) -> String {
    layer
        .view()
        .unwrap()
        .unwrap()
        .revision()
        .input_digest
        .clone()
}

#[test]
fn a_support_file_is_part_of_the_input_digest() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("a");
    publish(&mut layer, &s);
    let plain = digest_of(&mut layer);
    *s.support_inputs_mut() = vec![input("pyproject.toml", Some("aa"))];
    publish(&mut layer, &s);
    let with = digest_of(&mut layer);
    assert_ne!(plain, with);
    *s.support_inputs_mut() = vec![input("pyproject.toml", Some("bb"))];
    publish(&mut layer, &s);
    assert_ne!(digest_of(&mut layer), with);
    // The same file that did not exist is another input than a file with a hash.
    *s.support_inputs_mut() = vec![input("pyproject.toml", None)];
    publish(&mut layer, &s);
    let absent = digest_of(&mut layer);
    assert_ne!(absent, plain);
    // The same input gives the same digest.
    publish(&mut layer, &s);
    assert_eq!(digest_of(&mut layer), absent);
    let view = layer.view().unwrap().unwrap();
    assert_eq!(
        view.support_inputs().unwrap(),
        vec![crate::InputRecord {
            path: "pyproject.toml".into(),
            real_path: None,
            sha256: None,
        }]
    );
}

#[test]
fn a_support_file_is_checked_against_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let file = root.join("pyproject.toml");
    std::fs::write(&file, "[project]\n").unwrap();
    let mut s = snapshot("a");
    *s.support_inputs_mut() = vec![
        input("pyproject.toml", Some(&sha256_of("[project]\n"))),
        input("tsconfig.json", None),
    ];
    publish(&mut layer, &s);
    let view = layer.view().unwrap().unwrap();
    let inputs = view.support_inputs().unwrap();
    let state = |name: &str| {
        let record = inputs.iter().find(|i| i.path == name).unwrap();
        view.input_state(&root, record).unwrap()
    };
    assert_eq!(state("pyproject.toml"), FileState::Ok);
    assert_eq!(state("tsconfig.json"), FileState::Ok);
    std::fs::write(&file, "[project]\nname = 'x'\n").unwrap();
    assert_eq!(state("pyproject.toml"), FileState::Changed);
    std::fs::remove_file(&file).unwrap();
    assert_eq!(state("pyproject.toml"), FileState::Missing);
    // A file that appears after the run changes the input.
    std::fs::write(root.join("tsconfig.json"), "{}").unwrap();
    assert_eq!(state("tsconfig.json"), FileState::Changed);
}

/// Every fact row of the database as text, in table order. The revision row has a time, so
/// the dump skips it.
pub(crate) fn dump_facts(layer: &Metalayer) -> Vec<String> {
    let tables = [
        "root_member",
        "support_input",
        "file",
        "symbol",
        "occurrence",
        "site",
        "reference",
        "reference_candidate",
        "edge",
        "diagnostic",
        "lost_input",
        "file_reference",
    ];
    let mut out = Vec::new();
    for table in tables {
        let mut st = layer.db.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = st.column_count();
        let rows: Vec<String> = st
            .query_map([], |r| {
                let mut line = String::from(table);
                for i in 0..columns {
                    let v: rusqlite::types::Value = r.get(i)?;
                    line.push_str(&format!("|{v:?}"));
                }
                Ok(line)
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        out.extend(rows);
    }
    // Some tables have no rowid, so the row order is not fixed.
    out.sort();
    out
}

#[test]
fn a_republish_replaces_the_facts_with_the_same_facts() {
    for (name, s) in [("rich", rich()), ("vault", vault())] {
        let dir = tempfile::tempdir().unwrap();
        let mut layer = layer(dir.path());
        let first = publish(&mut layer, &s);
        let facts = dump_facts(&layer);
        assert!(!facts.is_empty(), "{name}: empty fixture");
        for round in 1..=2 {
            // A new tool version changes the key and no fact row, so the publish runs in full.
            let mut again = s.clone();
            again.set_tool_version(&format!("test-{round}"));
            assert_eq!(publish(&mut layer, &again), first + round, "{name}");
            assert_eq!(dump_facts(&layer), facts, "{name}: round {round}");
            assert_eq!(count(&layer, "revision"), 1, "{name}");
        }
        // The publish turns the foreign key checks on again.
        let enforced: i64 = layer
            .db
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(enforced, 1, "{name}");
        let violations: i64 = layer
            .db
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0, "{name}");
    }
}

#[test]
fn the_foreign_key_check_names_a_dangling_row() {
    let dir = tempfile::tempdir().unwrap();
    let layer = layer(dir.path());
    // The check reads the rows. It does not need the enforcement.
    layer.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    crate::publish::check_foreign_keys(&layer.db).unwrap();
    layer
        .db
        .execute(
            "INSERT INTO symbol (symbol, local, file_id, kind, display_name)
             VALUES ('local 1', 1, 99, 'Function', 'f')",
            [],
        )
        .unwrap();
    let error = crate::publish::check_foreign_keys(&layer.db).unwrap_err();
    assert!(error.to_string().contains("symbol"), "{error}");
}

/// Every row of the revision table as text, with the time.
fn dump_revision(layer: &Metalayer) -> Vec<String> {
    let mut st = layer
        .db
        .prepare("SELECT * FROM revision ORDER BY id")
        .unwrap();
    let columns = st.column_count();
    st.query_map([], |r| {
        let mut line = String::new();
        for i in 0..columns {
            let v: rusqlite::types::Value = r.get(i)?;
            line.push_str(&format!("|{v:?}"));
        }
        Ok(line)
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn publish_strict(layer: &mut Metalayer, s: &AnalysisResult, strict: bool) -> Published {
    layer
        .publish(
            s,
            &PublishOptions {
                record_strict: strict,
                replace_root_set: false,
            },
        )
        .unwrap()
}

#[test]
fn an_unchanged_rerun_skips_the_publish_and_keeps_every_row() {
    for (name, s) in [("rich", rich()), ("vault", vault())] {
        let dir = tempfile::tempdir().unwrap();
        let mut layer = layer(dir.path());
        let first = publish_strict(&mut layer, &s, false);
        assert!(!first.skipped, "{name}");
        // Fix the time, so that a new row would show.
        layer
            .db
            .execute(
                "UPDATE revision SET created_at = '2001-02-03T04:05:06Z'",
                [],
            )
            .unwrap();
        let facts = dump_facts(&layer);
        let revision = dump_revision(&layer);
        for _ in 0..2 {
            let again = publish_strict(&mut layer, &s, false);
            assert!(again.skipped, "{name}");
            assert_eq!(again.revision, first.revision, "{name}");
            assert_eq!(again.scip_sha256, first.scip_sha256, "{name}");
            assert_eq!(dump_facts(&layer), facts, "{name}");
            assert_eq!(dump_revision(&layer), revision, "{name}");
        }
        let enforced: i64 = layer
            .db
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(enforced, 1, "{name}");
    }
}

#[test]
fn a_skipped_publish_still_checks_the_root_set() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &snapshot("a"));
    let mut other = snapshot("a");
    other.set_project_root("/other");
    let refused = layer.publish(&other, &PublishOptions::default());
    assert!(matches!(refused, Err(ScippyError::RootSetMismatch { .. })));
}

/// Each case changes one thing that a publish writes. The next publish must run in full.
#[test]
fn any_change_of_what_a_publish_writes_publishes_again() {
    type Change = fn(&mut AnalysisResult);
    let changes: Vec<(&str, Change)> = vec![
        ("source", |s| {
            s.documents_mut()[0].source = "x = 22\n".into();
            s.documents_mut()[0].sha256 = Some(sha256_hex(b"x = 22\n"));
        }),
        ("source size only", |s| {
            let d = &mut s.documents_mut()[0];
            d.source = format!("{}#", d.source).into();
        }),
        ("document language", |s| {
            s.documents_mut()[0].language = "Other".into()
        }),
        ("document pack", |s| s.documents_mut()[0].pack = None),
        ("real path", |s| {
            s.documents_mut()[0].real_path = Some("/real/a.py".into())
        }),
        ("stale", |s| s.documents_mut()[0].stale = true),
        ("occurrence", |s| {
            s.documents_mut()[0]
                .occurrences
                .push(occurrence(0, 1, "g . . . a.", "reference"))
        }),
        ("declared symbol", |s| {
            s.documents_mut()[0].symbols.push(symbol("g . . . f()."))
        }),
        ("symbol kind", |s| {
            let mut declared = symbol("g . . . f().");
            declared.kind = SymbolKind::Class;
            s.documents_mut()[0].symbols.push(declared);
        }),
        ("symbol edge", |s| {
            let mut declared = symbol("g . . . f().");
            declared.implements = vec![sym("g . . . base.")];
            s.documents_mut()[0].symbols.push(declared);
        }),
        ("site", |s| {
            s.documents_mut()[0].sites.push(scippy_core::AnalysisSite {
                symbol: sym("g . . . f()."),
                kind: DeclKind::Function,
                name: "f".into(),
                anchor: (0, 1),
                extent: (0, 5),
                body: None,
                container: None,
            })
        }),
        ("reference target", |s| {
            s.references_mut()[0].outcome = resolved("b")
        }),
        ("reference span", |s| s.references_mut()[0].end = 2),
        ("reference kind", |s| {
            s.references_mut()[0].kind = Some(scippy_core::ReferenceKind::Member)
        }),
        ("reference limit", |s| {
            s.references_mut()[0].outcome = kept("a", KeptBound::Work);
        }),
        ("reference outcome", |s| {
            s.references_mut()[0].outcome = unresolved("no-path")
        }),
        ("extra reference", |s| {
            s.references_mut()
                .push(reference("a.py", 2, 3, resolved("a")))
        }),
        ("edge", |s| s.edges_mut().push(edge("link", "a.py", (0, 1)))),
        ("external symbol", |s| {
            s.external_symbols_mut().push(symbol("g . . . ext."))
        }),
        ("diagnostic", |s| {
            s.diagnostics_mut().push(AnalysisDiagnostic {
                severity: Severity::Warning,
                stage: Stage::Discover,
                file: None,
                range: None,
                code: "some-code".into(),
                message: "text".into(),
            })
        }),
        ("lost file", |s| {
            s.lost_files_mut().push(lost("b.py", "file-too-large"));
            derive_losses(s);
        }),
        ("support input", |s| {
            *s.support_inputs_mut() = vec![input("pyproject.toml", Some("aa"))]
        }),
        ("support input path", |s| {
            *s.support_inputs_mut() = vec![scippy_core::AnalysisInput {
                path: "pyproject.toml".into(),
                real_path: Some("/real/pyproject.toml".into()),
                sha256: None,
            }]
        }),
        ("options", |s| *s.options_mut() = "other".into()),
        ("tool version", |s| s.set_tool_version("other")),
        ("shards", |s| *s.shards_mut() = vec!["root".into()]),
        ("project root only", |s| {
            s.set_root_mode(scippy_core::RootMode::ProjectOnly)
        }),
        ("roots links only", |s| {
            s.set_root_mode(scippy_core::RootMode::LinksOnly)
        }),
    ];
    for (name, change) in changes {
        let dir = tempfile::tempdir().unwrap();
        let mut layer = layer(dir.path());
        let first = publish_strict(&mut layer, &snapshot("a"), false);
        let mut changed = snapshot("a");
        change(&mut changed);
        let second = publish_strict(&mut layer, &changed, false);
        assert!(!second.skipped, "{name}: the change must publish");
        assert_eq!(second.revision, first.revision + 1, "{name}");
        assert_eq!(count(&layer, "revision"), 1, "{name}");
        // The same change again is an unchanged rerun.
        let third = publish_strict(&mut layer, &changed, false);
        assert!(third.skipped, "{name}: the rerun must skip");
        assert_eq!(third.revision, second.revision, "{name}");
    }
}

#[test]
fn a_change_of_only_the_scip_bytes_publishes_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let s = snapshot("a");
    let first = publish_with(&mut layer, &s, SCIP);
    let again = publish_with(&mut layer, &s, b"other scip");
    assert_eq!(again, first + 1);
    let info = layer.view().unwrap().unwrap().revision().clone();
    assert_eq!(info.scip_sha256, sha256_hex(b"other scip"));
    // The same bytes again are an unchanged rerun.
    assert_eq!(publish_with(&mut layer, &s, b"other scip"), again);
}

/// Two snapshots that differ only in the ambiguity kind of one reference.
fn ambiguity_snapshot(kind: AmbiguityKind) -> AnalysisResult {
    let mut s = snapshot("a");
    s.references_mut().push(reference(
        "a.py",
        2,
        3,
        ambiguous(&["g . . . a.", "g . . . b."], kind),
    ));
    s
}

#[test]
fn a_change_of_only_the_ambiguity_kind_publishes_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let first = publish_strict(
        &mut layer,
        &ambiguity_snapshot(AmbiguityKind::Competing),
        false,
    );
    let union = ambiguity_snapshot(AmbiguityKind::Union);
    let second = publish_strict(&mut layer, &union, false);
    assert!(!second.skipped, "the new kind must publish");
    assert_eq!(second.revision, first.revision + 1);
    assert!(publish_strict(&mut layer, &union, false).skipped);
    let view = layer.view().unwrap().unwrap();
    let rows = view.references(ReferenceQuery::default()).unwrap();
    let kinds: Vec<_> = rows
        .iter()
        .filter_map(|r| match &r.outcome {
            StoredOutcome::Ambiguous { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, [AmbiguityKind::Union]);
}

#[test]
fn the_database_requires_the_ambiguity_for_ambiguous_rows_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = ambiguity_snapshot(AmbiguityKind::Competing);
    s.references_mut()
        .push(reference("a.py", 4, 5, resolved("g . . . a.")));
    s.references_mut()
        .push(reference("a.py", 6, 7, unresolved("no-path")));
    publish(&mut layer, &s);
    let set = |start: i64, value: &str| {
        layer.db.execute(
            &format!("UPDATE reference SET ambiguity = {value} WHERE start = {start}"),
            [],
        )
    };
    // A resolved or an unresolved row refuses an ambiguity.
    assert!(set(4, "'union'").is_err());
    assert!(set(6, "'competing'").is_err());
    // An ambiguous row refuses no ambiguity, and an unknown one.
    assert!(set(2, "NULL").is_err());
    assert!(set(2, "'bogus'").is_err());
    assert!(set(2, "'union'").is_ok());
}

#[test]
fn the_flags_of_the_run_decide_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let s = snapshot("a");
    let first = publish_strict(&mut layer, &s, false);
    // `--strict` is a flag that the revision records.
    let strict = publish_strict(&mut layer, &s, true);
    assert!(!strict.skipped);
    assert_eq!(strict.revision, first.revision + 1);
    assert!(publish_strict(&mut layer, &s, true).skipped);
    let not_strict = publish_strict(&mut layer, &s, false);
    assert!(!not_strict.skipped);
    assert_eq!(not_strict.revision, strict.revision + 1);
}

#[test]
fn a_change_that_the_facts_do_not_hold_still_skips() {
    // The identity record `decl` is in the snapshot, but not in the facts.
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("a");
    s.documents_mut()[0].symbols = vec![symbol("g . . . f().")];
    let first = publish_strict(&mut layer, &s, false);
    s.documents_mut()[0].symbols[0].decl = Some(scippy_core::DeclRecord::default());
    let again = publish_strict(&mut layer, &s, false);
    assert!(again.skipped);
    assert_eq!(again.revision, first.revision);
}

#[test]
fn a_database_of_the_previous_format_publishes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    let s = snapshot("a");
    publish(&mut Metalayer::open(&path).unwrap(), &s);
    // Make the file look like format 13: no `publish_key` column.
    Connection::open(&path)
        .unwrap()
        .execute_batch(&format!(
            "ALTER TABLE revision DROP COLUMN publish_key;
             PRAGMA user_version={};",
            SCHEMA_VERSION - 1
        ))
        .unwrap();
    let mut layer = Metalayer::open(&path).unwrap();
    assert!(layer.view().unwrap().is_none());
    let published = publish_strict(&mut layer, &s, false);
    assert!(!published.skipped);
    assert_eq!(published.revision, 1);
    assert!(publish_strict(&mut layer, &s, false).skipped);
}

#[test]
fn a_skipped_publish_keeps_the_identity_binding_of_an_equal_digest() {
    use crate::identity::IdentityStore;
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let identity = dir.path().join("identity.sqlite");
    let ids = FixedIds::new("2026-01-01T00:00:00Z");
    let s = rich();
    let options = PublishOptions::default();
    let first = layer
        .publish_with_identity_ids(&s, &options, &identity, &ids)
        .unwrap();
    assert!(!first.skipped);
    assert!(!first.rebind.as_ref().unwrap().skipped);
    let again = layer
        .publish_with_identity_ids(&s, &options, &identity, &ids)
        .unwrap();
    assert!(again.skipped);
    assert_eq!(again.revision, first.revision);
    // The identity store sees an equal digest and does nothing, as for a full publish.
    assert!(again.rebind.as_ref().unwrap().skipped);
    let store = IdentityStore::open(&identity, &Default::default()).unwrap();
    let digest: String = layer
        .db
        .query_row("SELECT input_digest FROM revision", [], |r| r.get(0))
        .unwrap();
    assert_eq!(store.bound_input_digest().unwrap(), Some(digest));
}

/// The names of the indexes of the database.
fn index_names(layer: &Metalayer) -> Vec<String> {
    let mut st = layer
        .db
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap();
    st.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_publish_keeps_every_index_and_a_failed_publish_rolls_the_indexes_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let fresh = index_names(&layer);
    assert!(fresh.len() >= 10, "{fresh:?}");
    publish(&mut layer, &rich());
    assert_eq!(index_names(&layer), fresh);
    // A reference in an unknown file fails the publish after the indexes went.
    let mut bad = rich();
    bad.references_mut()
        .push(reference("none.py", 0, 1, resolved("g . . . f().")));
    assert!(layer.publish(&bad, &PublishOptions::default()).is_err());
    assert_eq!(index_names(&layer), fresh);
    assert_eq!(count(&layer, "revision"), 1);
}

#[test]
fn the_relation_equals_the_aggregate_of_the_support_view() {
    for (name, s) in [("rich", rich()), ("vault", vault())] {
        let dir = tempfile::tempdir().unwrap();
        let mut layer = layer(dir.path());
        publish(&mut layer, &s);
        let rows = |sql: &str| -> Vec<String> {
            let mut st = layer.db.prepare(sql).unwrap();
            st.query_map([], |r| {
                Ok(format!(
                    "{}|{}|{}|{}|{}",
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
        };
        let stored = rows(
            "SELECT file_id, target_id, kind, supports, limited FROM file_reference
             ORDER BY file_id, target_id, kind",
        );
        let viewed = rows(
            "SELECT file_id, target_id, kind, count(*), count(limited) FROM support
             GROUP BY file_id, target_id, kind ORDER BY file_id, target_id, kind",
        );
        assert!(!stored.is_empty(), "{name}");
        assert_eq!(stored, viewed, "{name}");
    }
}

// ---- Strictness ----

fn lossy_at(path: &str) -> AnalysisResult {
    let mut s = snapshot("a");
    *s.lost_files_mut() = vec![lost(path, "syntax-error")];
    derive_losses(&mut s);
    s
}

#[test]
fn off_never_refuses_and_run_refuses_any_lost_input() {
    let lossy = lossy_at("bad.py");
    assert!(Strictness::Off.check(&lossy).is_ok());
    let refusal = Strictness::Run.check(&lossy).unwrap_err();
    assert!(refusal.scope.is_none());
    assert!(matches!(refusal.error(), ScippyError::Incomplete));
    assert!(Strictness::Run.check(&snapshot("a")).is_ok());
}

#[test]
fn a_limited_search_is_not_refused() {
    let mut limited = snapshot("a");
    limited
        .references_mut()
        .push(reference("a.py", 2, 3, kept("a", KeptBound::Work)));
    limited.references_mut().push(reference(
        "a.py",
        4,
        5,
        ReferenceOutcome::Bounded { bound: Bound::Work },
    ));
    assert!(!limited.analysis_exact());
    assert!(limited.input_complete());
    let selection = Scope::new(&["a.py"]).unwrap();
    for strictness in [Strictness::Run, Strictness::Scope(selection)] {
        assert!(strictness.check(&limited).is_ok(), "{strictness:?}");
    }
}

#[test]
fn a_scope_refuses_lost_input_inside_the_selection_only() {
    let lossy = lossy_at("lib/bad.py");
    let inside = Strictness::Scope(Scope::new(&["lib"]).unwrap());
    let refusal = inside.check(&lossy).unwrap_err();
    let scope = refusal.scope.expect("the lost input inside the selection");
    assert_eq!(scope.lost_files.len(), 1);
    let outside = Strictness::Scope(Scope::new(&["app"]).unwrap());
    assert!(outside.check(&lossy).is_ok());
    assert!(outside.selection(&lossy).is_some());
    // Only a strict run without a selection records the flag.
    assert!(Strictness::Run.recorded());
    assert!(!outside.recorded());
    assert!(!Strictness::Off.recorded());
}

// ---- Review fixes: the root-set guard, the strict backstop, the SCIP bytes ----

/// The stored state of a database file: the version, and the count of revisions and files.
fn stored_state(path: &Path) -> (i32, i64, i64) {
    let db = Connection::open(path).unwrap();
    let version = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    let count = |table: &str| -> i64 {
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    (version, count("revision"), count("file"))
}

/// A database of the previous format that holds one revision of the project `/project`.
fn previous_format_database(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("old.sqlite");
    publish(&mut Metalayer::open(&path).unwrap(), &snapshot("a"));
    Connection::open(&path)
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version={};", SCHEMA_VERSION - 1))
        .unwrap();
    path
}

fn guard<'a>(
    key: &'a str,
    root: &'a str,
    replace: bool,
    refuse: &'a dyn Fn() -> Result<(), ScippyError>,
) -> crate::schema::RebuildGuard<'a> {
    crate::schema::RebuildGuard {
        root_key: key,
        project_root: root,
        replace_root_set: replace,
        refuse_first: refuse,
    }
}

#[test]
fn a_rebuild_checks_the_root_set_before_it_drops_anything() {
    let dir = tempfile::tempdir().unwrap();
    let path = previous_format_database(dir.path());
    let before = stored_state(&path);
    assert_eq!(before, (SCHEMA_VERSION - 1, 1, 1));
    let ok = || Ok(());
    let other = sha256_hex(b"/other");
    let refused = Metalayer::open_guarded(&path, &guard(&other, "/other", false, &ok));
    match refused {
        Err(ScippyError::RootSetMismatch { stored, requested }) => {
            assert_eq!(
                (stored.as_str(), requested.as_str()),
                ("/project", "/other")
            );
        }
        Err(other) => panic!("expected a root set mismatch, got {other}"),
        Ok(_) => panic!("the open must refuse another root set"),
    }
    // The refusal left the old database as it was: same version, same rows.
    assert_eq!(stored_state(&path), before);
    // The same root set rebuilds.
    let same = sha256_hex(b"/project");
    drop(Metalayer::open_guarded(&path, &guard(&same, "/project", false, &ok)).unwrap());
    assert_eq!(stored_state(&path), (SCHEMA_VERSION, 0, 0));
}

#[test]
fn a_rebuild_may_replace_the_root_set_when_the_run_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = previous_format_database(dir.path());
    let ok = || Ok(());
    let other = sha256_hex(b"/other");
    drop(Metalayer::open_guarded(&path, &guard(&other, "/other", true, &ok)).unwrap());
    assert_eq!(stored_state(&path), (SCHEMA_VERSION, 0, 0));
}

#[test]
fn a_rebuild_runs_every_other_refusal_before_it_drops_anything() {
    let dir = tempfile::tempdir().unwrap();
    let path = previous_format_database(dir.path());
    let before = stored_state(&path);
    let refuse = || Err(ScippyError::Storage("the identity store refuses".into()));
    let key = sha256_hex(b"/project");
    let refused = Metalayer::open_guarded(&path, &guard(&key, "/project", false, &refuse));
    assert!(matches!(refused, Err(ScippyError::Storage(m)) if m.contains("identity store")));
    assert_eq!(stored_state(&path), before);
}

#[test]
fn a_rebuild_with_an_unreadable_root_set_is_not_refused() {
    // A database of an old format may lack the table of the root set. Nothing can mismatch.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ancient.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute_batch(&format!(
            "PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version=2;
             CREATE TABLE snapshot (id INTEGER PRIMARY KEY);"
        ))
        .unwrap();
    let ok = || Ok(());
    let key = sha256_hex(b"/project");
    drop(Metalayer::open_guarded(&path, &guard(&key, "/project", false, &ok)).unwrap());
    assert_eq!(stored_state(&path), (SCHEMA_VERSION, 0, 0));
}

#[test]
fn a_read_only_open_of_a_newer_database_says_to_use_a_newer_scippy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layer.sqlite");
    publish(&mut Metalayer::open(&path).unwrap(), &snapshot("a"));
    Connection::open(&path)
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version={};", SCHEMA_VERSION + 1))
        .unwrap();
    let message = match Metalayer::open_read_only(&path) {
        Err(ScippyError::Storage(message)) => message,
        Err(other) => panic!("expected a storage error, got {other}"),
        Ok(_) => panic!("the open must fail"),
    };
    assert!(message.contains("use a newer scippy"), "{message}");
    assert!(!message.contains("rebuild"), "{message}");
    // The advice of a write open is the same.
    assert_eq!(open_error(&path), message);
    // An older database still gets the rebuild advice.
    Connection::open(&path)
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version={};", SCHEMA_VERSION - 1))
        .unwrap();
    let older = match Metalayer::open_read_only(&path) {
        Err(ScippyError::Storage(message)) => message,
        _ => panic!("an older database must fail"),
    };
    assert!(
        older.contains("run `scippy index` to rebuild it"),
        "{older}"
    );
}

#[test]
fn a_publish_refuses_strict_with_lost_input_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let mut s = snapshot("t");
    s.lost_files_mut().push(lost("b.py", "file-too-large"));
    derive_losses(&mut s);
    assert!(!s.input_complete());
    let options = PublishOptions {
        record_strict: true,
        replace_root_set: false,
    };
    assert!(matches!(
        layer.publish(&s, &options),
        Err(ScippyError::Incomplete)
    ));
    assert!(
        layer.view().unwrap().is_none(),
        "the refusal stored nothing"
    );
    // Without `record_strict`, the same result publishes, and it records the lost input.
    publish_strict(&mut layer, &s, false);
    let view = layer.view().unwrap().unwrap();
    assert!(!view.revision().input_complete && !view.revision().strict);
}

#[test]
fn the_database_refuses_a_strict_revision_with_lost_input() {
    // The backstop for a writer that skips the check of the publish.
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish(&mut layer, &snapshot("t"));
    let insert = |strict: i64, complete: i64| {
        layer.db.execute(
            "INSERT INTO revision (id, input_digest, publish_key, tool_version, position_encoding,
                                   input_complete, analysis_exact, strict, project_root_only,
                                   roots_links_only, scip_sha256, scip_size)
             VALUES (9, 'd', 'k', 't', 'utf8-byte', ?1, 1, ?2, 0, 0, 's', 0)",
            rusqlite::params![complete, strict],
        )
    };
    assert!(insert(1, 0).is_err(), "strict=1 with input_complete=0");
    assert!(insert(1, 1).is_ok());
}

#[test]
fn a_publish_takes_its_scip_bytes_from_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    let s = snapshot("t");
    let bytes = s.scip_bytes().unwrap().to_vec();
    assert!(!bytes.is_empty());
    layer.publish(&s, &PublishOptions::default()).unwrap();
    {
        let view = layer.view().unwrap().unwrap();
        assert_eq!(view.revision().scip_sha256, sha256_hex(&bytes));
        assert_eq!(view.revision().scip_size, bytes.len() as u64);
    }
    // Another result has other bytes, and the publish follows them.
    let mut other = snapshot("t");
    other.documents_mut()[0]
        .occurrences
        .push(occurrence(0, 1, "g . . . p.a.", "reference"));
    let other_bytes = other.scip_bytes().unwrap().to_vec();
    assert_ne!(other_bytes, bytes);
    layer.publish(&other, &PublishOptions::default()).unwrap();
    let view = layer.view().unwrap().unwrap();
    assert_eq!(view.revision().scip_sha256, sha256_hex(&other_bytes));
}
