//! The incremental publish equals a full publish, row by row, with the row ids left out.

use std::collections::BTreeMap;

use scippy_core::{
    AmbiguityKind, AnalysisDiagnostic, AnalysisDocument, AnalysisEdge, AnalysisFile,
    AnalysisOccurrence, AnalysisReference, AnalysisResult, AnalysisSite, AnalysisSymbol,
    Candidates, ReferenceOutcome,
};

use crate::publish::sha256_hex;
use crate::publish_incremental::LAST_INCREMENTAL;
use crate::tests::{
    decl_kind_of, kind_of, layer, path_of, publish_with, reason_of, rich, role, sym, vault,
};
use crate::*;

/// Every fact row as text, with each row id replaced by the name that it stands for. The dump
/// holds the revision flags, and it leaves out the time and the digests of the revision.
fn canonical(layer: &Metalayer) -> Vec<String> {
    // The text of a symbol: its name, and the file for a local symbol.
    let sym = |column: &str| {
        format!(
            "(SELECT s.symbol || CASE WHEN s.local = 1 THEN '@' ||
               (SELECT path FROM file WHERE id = s.file_id) ELSE '' END
             FROM symbol s WHERE s.id = {column})"
        )
    };
    let path = |column: &str| format!("(SELECT path FROM file WHERE id = {column})");
    let span = |column: &str| {
        format!(
            "(SELECT f.path || ':' || r.start || '-' || r.end FROM reference r
              JOIN file f ON f.id = r.file_id WHERE r.id = {column})"
        )
    };
    let queries: Vec<(&str, String)> = vec![
        ("root_member", "SELECT path FROM root_member".into()),
        ("root_set", "SELECT key, project_root FROM root_set".into()),
        (
            "support_input",
            "SELECT path, real_path, sha256 FROM support_input".into(),
        ),
        (
            "file",
            "SELECT path, pack, language, status, reason, sha256, size, real_path, stale, digest
             FROM file"
                .into(),
        ),
        (
            "symbol",
            format!(
                "SELECT {}, local, {}, kind, display_name FROM symbol x",
                sym("x.id"),
                path("x.file_id")
            ),
        ),
        (
            "occurrence",
            format!(
                "SELECT {}, start, end, {}, role FROM occurrence x",
                path("x.file_id"),
                sym("x.symbol_id")
            ),
        ),
        (
            "site",
            format!(
                "SELECT {}, {}, kind, name, anchor_start, anchor_end, start, end, body_start,
                        body_end,
                        (SELECT c.anchor_start || '-' || c.anchor_end || ':' || c.name
                           FROM site c WHERE c.id = x.container_id)
                 FROM site x",
                path("x.file_id"),
                sym("x.symbol_id")
            ),
        ),
        (
            "reference",
            format!(
                "SELECT {}, start, end, kind, outcome, {}, reason, limited, ambiguity FROM reference x",
                path("x.file_id"),
                sym("x.target_id")
            ),
        ),
        (
            "reference_candidate",
            format!(
                "SELECT {}, ordinal, {} FROM reference_candidate x",
                span("x.reference_id"),
                sym("x.symbol_id")
            ),
        ),
        (
            "edge",
            format!(
                "SELECT kind, {}, {}, {}, start, end, {}, {}, link_kind, label, state,
                        anchor_state FROM edge x",
                path("x.file_id"),
                sym("x.source_id"),
                sym("x.target_id"),
                span("x.reference_id"),
                span("x.anchor_reference_id")
            ),
        ),
        (
            "diagnostic",
            "SELECT severity, stage, code, message, path, start, end FROM diagnostic".into(),
        ),
        (
            "lost_input",
            "SELECT scope, path, reason FROM lost_input".into(),
        ),
        (
            "file_reference",
            format!(
                "SELECT {}, {}, kind, supports, limited FROM file_reference x",
                path("x.file_id"),
                sym("x.target_id")
            ),
        ),
        (
            "revision",
            "SELECT count(*), input_digest, publish_key, tool_version, input_complete,
                    analysis_exact, strict, project_root_only, roots_links_only, scip_sha256,
                    scip_size FROM revision"
                .into(),
        ),
    ];
    let mut out = Vec::new();
    for (table, sql) in queries {
        let mut st = layer.db.prepare(&sql).unwrap();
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
    out.sort();
    out
}

fn violations(layer: &Metalayer) -> i64 {
    layer
        .db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap()
}

/// A result with the SCIP bytes that its publish writes. The bytes of a test run stand for the
/// encoding of the result.
#[derive(Clone)]
struct Scipped {
    result: AnalysisResult,
    scip: Vec<u8>,
}

impl Scipped {
    fn new(result: AnalysisResult) -> Self {
        Self {
            result,
            scip: b"scip".to_vec(),
        }
    }
}

impl std::ops::Deref for Scipped {
    type Target = AnalysisResult;
    fn deref(&self) -> &AnalysisResult {
        &self.result
    }
}

impl std::ops::DerefMut for Scipped {
    fn deref_mut(&mut self) -> &mut AnalysisResult {
        &mut self.result
    }
}

fn publish_scipped(layer: &mut Metalayer, s: &Scipped) -> i64 {
    publish_with(layer, s, &s.scip)
}

/// Publish `s` into `layer`, publish it again into a new database, and compare the two. Return
/// whether the first publish ran incrementally.
fn publish_and_compare(layer: &mut Metalayer, s: &Scipped, what: &str) -> bool {
    LAST_INCREMENTAL.with(|m| m.set(None));
    publish_scipped(layer, s);
    let incremental = LAST_INCREMENTAL.with(|m| m.get()).expect("a publish ran");
    let dir = tempfile::tempdir().unwrap();
    let mut fresh = crate::tests::layer(dir.path());
    publish_scipped(&mut fresh, s);
    assert_eq!(
        LAST_INCREMENTAL.with(|m| m.get()),
        Some(false),
        "{what}: a new database publishes in full"
    );
    let (got, want) = (canonical(layer), canonical(&fresh));
    if got != want {
        let only_got: Vec<_> = got.iter().filter(|l| !want.contains(l)).collect();
        let only_want: Vec<_> = want.iter().filter(|l| !got.contains(l)).collect();
        panic!(
            "{what}: the incremental publish differs from a full publish\n\
             only incremental: {only_got:#?}\nonly full: {only_want:#?}"
        );
    }
    assert_eq!(violations(layer), 0, "{what}");
    let enforced: i64 = layer
        .db
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(enforced, 1, "{what}");
    incremental
}

fn changed(s: &Scipped) -> Scipped {
    // A new SCIP byte string changes the publish key, so the publish does not skip.
    let mut s = s.clone();
    s.scip.push(b'!');
    s
}

#[test]
fn an_edit_in_the_rich_fixture_publishes_incrementally_and_equals_a_full_publish() {
    for (name, base) in [
        ("rich", Scipped::new(rich())),
        ("vault", Scipped::new(vault())),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut layer = layer(dir.path());
        assert!(!publish_and_compare(&mut layer, &base, name));
        // Only the SCIP bytes change: no file changes, and the rows stay.
        let same_files = changed(&base);
        assert!(publish_and_compare(&mut layer, &same_files, name));
        // One document gains an occurrence and a reference.
        let mut edit = same_files.clone();
        let doc = &mut edit.documents_mut()[0];
        doc.source = format!("{}more\n", doc.source).into();
        doc.sha256 = Some(sha256_hex(doc.source.as_bytes()));
        let path = doc.path.as_str().to_owned();
        doc.occurrences.push(AnalysisOccurrence {
            start: 70,
            end: 71,
            symbol: sym("g . . . brand.new."),
            role: role("reference"),
        });
        edit.references_mut().push(AnalysisReference {
            path,
            start: 70,
            end: 71,
            outcome: ReferenceOutcome::Resolved {
                target: "g . . . brand.new.".into(),
                limit: None,
            },
            kind: None,
        });
        assert!(publish_and_compare(&mut layer, &edit, name));
    }
}

// ---- A generated project ----

/// A small deterministic generator. The tests need no random crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// The global symbols that files declare and name. The last one has an external record, and
/// the one before it has no record at all.
const POOL: [&str; 8] = [
    "g . . . p.a.",
    "g . . . p.b.",
    "g . . . p.c.",
    "g . . . p.d.",
    "g . . . p.e.",
    "g . . . p.f.",
    "g . . . p.unknown.",
    "g . . . p.ext.",
];

#[derive(Clone, Debug)]
struct Reference {
    /// The index in `POOL`, or none for a local symbol.
    target: Option<usize>,
    kind: u8,
    import: bool,
}

#[derive(Clone, Debug)]
struct Source {
    version: u32,
    declares: Vec<usize>,
    kind: &'static str,
    references: Vec<Reference>,
    /// A lost record with this reason covers the file.
    lost: Option<&'static str>,
    /// The file has a document. A file with no document is a lost file only.
    document: bool,
}

#[derive(Clone, Debug, Default)]
struct Project {
    files: BTreeMap<String, Source>,
    diagnostics: Vec<String>,
    shards: Vec<String>,
    support: Vec<String>,
}

const NAMES: [&str; 14] = [
    "a.py",
    "b.py",
    "c.py",
    "d.py",
    "e.py",
    "f.py",
    "g.py",
    "pkg/a.py",
    "pkg/b.py",
    "z.py",
    "notes/a.md",
    "notes/b.md",
    "aa.py",
    "0.py",
];

fn random_source(rng: &mut Rng) -> Source {
    let mut declares = Vec::new();
    for symbol in 0..POOL.len() - 1 {
        if rng.chance(25) {
            declares.push(symbol);
        }
    }
    let references = (0..rng.below(7))
        .map(|_| Reference {
            target: if rng.chance(15) {
                None
            } else {
                Some(rng.below(POOL.len()))
            },
            kind: rng.below(5) as u8,
            import: rng.chance(30),
        })
        .collect();
    Source {
        version: rng.below(3) as u32,
        declares,
        kind: ["Function", "Class", "Variable"][rng.below(3)],
        references,
        lost: if rng.chance(10) {
            Some(["shadowed-file", "syntax-error", "file-too-large"][rng.below(3)])
        } else {
            None
        },
        document: true,
    }
}

fn random_project(rng: &mut Rng, files: usize) -> Project {
    let mut p = Project::default();
    for _ in 0..files {
        p.files
            .insert(NAMES[rng.below(NAMES.len())].to_owned(), random_source(rng));
    }
    p
}

fn symbol_record(name: &str, kind: &str) -> AnalysisSymbol {
    AnalysisSymbol {
        symbol: sym(name),
        kind: kind_of(kind),
        display_name: name
            .trim_matches(|c| c == 'g' || c == ' ' || c == '.')
            .into(),
        implements: Vec::new(),
        references: Vec::new(),
        decl: None,
    }
}

/// The snapshot that a project gives. It follows the rules of a real run: a link edge names a
/// reference by its span, and the flags follow from the rows.
fn snapshot_of(p: &Project, round: u32) -> Scipped {
    let mut s = AnalysisResult::synthetic();
    *s.external_symbols_mut() = vec![symbol_record(POOL[7], "Function")];
    *s.shards_mut() = p.shards.clone();
    for name in &p.support {
        s.support_inputs_mut().push(scippy_core::AnalysisInput {
            path: name.clone(),
            real_path: None,
            sha256: Some(sha256_hex(name.as_bytes())),
        });
    }
    for (path, f) in &p.files {
        let source = format!("source {} of {path}\n", f.version);
        if let Some(reason) = f.lost {
            s.lost_files_mut().push(AnalysisFile {
                path: path.clone(),
                pack: Some("python".into()),
                real_path: None,
                status: reason_of(reason).file_status().into(),
                reason: reason.into(),
                sha256: None,
            });
            if matches!(reason_of(reason).file_status(), "skipped" | "failed") {
                s.lost_input_mut()
                    .push(scippy_core::InputLoss::at_text(path, reason_of(reason)));
            }
        }
        if !f.document {
            continue;
        }
        let mut d = AnalysisDocument {
            path: path_of(path),
            language: "Python".into(),
            pack: Some("python".into()),
            identity: scippy_core::IdentityFamily::Code,
            real_path: None,
            sha256: Some(sha256_hex(source.as_bytes())),
            source: source.into(),
            stale: false,
            occurrences: Vec::new(),
            symbols: vec![symbol_record("local 0", "Variable")],
            sites: Vec::new(),
        };
        let mut at = 0u32;
        for (n, symbol) in f.declares.iter().enumerate() {
            let name = POOL[*symbol];
            d.symbols.push(symbol_record(name, f.kind));
            d.occurrences.push(AnalysisOccurrence {
                start: at,
                end: at + 3,
                symbol: sym(name),
                role: role("definition"),
            });
            d.sites.push(AnalysisSite {
                symbol: sym(name),
                kind: decl_kind_of(&f.kind.to_lowercase()),
                name: name.into(),
                anchor: (at, at + 3),
                extent: (at, at + 9),
                body: (n % 2 == 0).then_some((at + 4, at + 9)),
                container: (n > 0).then_some(0),
            });
            at += 10;
        }
        at = 1000;
        for (n, r) in f.references.iter().enumerate() {
            let target = match r.target {
                Some(i) => POOL[i],
                None => "local 0",
            };
            let (start, end) = (at, at + 4);
            at += 10;
            let mut limit = None;
            if r.kind == 1 && r.target.is_some() {
                limit = Some(KeptBound::Work);
            }
            let outcome = match r.kind {
                0 | 1 => ReferenceOutcome::Resolved {
                    target: target.into(),
                    limit,
                },
                2 => ReferenceOutcome::Ambiguous {
                    candidates: Candidates::new(vec![
                        POOL[n % 5].into(),
                        POOL[(n + 1) % 5].into(),
                        target.into(),
                    ])
                    .unwrap(),
                    kind: if n % 2 == 0 {
                        AmbiguityKind::Union
                    } else {
                        AmbiguityKind::Competing
                    },
                    unordered: false,
                },
                3 => ReferenceOutcome::Unresolved {
                    reason: "no-path".into(),
                },
                _ => ReferenceOutcome::Bounded { bound: Bound::Work },
            };
            if matches!(outcome, ReferenceOutcome::Resolved { .. }) {
                d.occurrences.push(AnalysisOccurrence {
                    start,
                    end,
                    symbol: sym(target),
                    role: role(if r.import { "import" } else { "reference" }),
                });
            }
            s.references_mut().push(AnalysisReference {
                path: path.clone(),
                start,
                end,
                outcome,
                kind: None,
            });
            if n % 3 == 0 {
                s.edges_mut().push(AnalysisEdge {
                    kind: if n % 2 == 0 { "link" } else { "embed" }.into(),
                    path: path.clone(),
                    source: None,
                    span: (start, end),
                    reference_span: Some((start, end)),
                    anchor_span: None,
                    link_kind: Some("wikilink".into()),
                    label: Some("label".into()),
                    state: Some("resolved".into()),
                    anchor_state: Some("none".into()),
                });
            }
        }
        if let Some(first) = f.declares.first() {
            let mut inherit = AnalysisEdge {
                kind: "inheritance".into(),
                path: path.clone(),
                source: Some(POOL[*first].into()),
                span: (0, 3),
                reference_span: None,
                anchor_span: None,
                link_kind: None,
                label: None,
                state: None,
                anchor_state: None,
            };
            inherit.source = Some(POOL[*first].into());
            s.edges_mut().push(inherit);
            if let Some(info) = d.symbols.get_mut(1) {
                info.implements = vec![sym(POOL[6])];
                info.references = vec![sym(POOL[(*first + 1) % 5])];
            }
        }
        s.documents_mut().push(d);
    }
    for (n, text) in p.diagnostics.iter().enumerate() {
        s.diagnostics_mut().push(AnalysisDiagnostic {
            severity: scippy_core::Severity::Warning,
            stage: scippy_core::Stage::Parse,
            file: (n % 2 == 0).then(|| "a.py".to_owned()),
            range: None,
            code: "warn".into(),
            message: text.clone(),
        });
    }
    Scipped {
        result: s,
        scip: format!("scip{round}").into_bytes(),
    }
}

/// Change a project in one way that a real run can show.
fn mutate(p: &mut Project, rng: &mut Rng) {
    let names: Vec<String> = p.files.keys().cloned().collect();
    match rng.below(9) {
        0 | 1 => {
            // Edit one file.
            if let Some(name) = names.get(rng.below(names.len().max(1))) {
                let source = random_source(rng);
                p.files.insert(name.clone(), source);
            }
        }
        2 => {
            // A new file.
            p.files
                .insert(NAMES[rng.below(NAMES.len())].to_owned(), random_source(rng));
        }
        3 => {
            // A file goes.
            if let Some(name) = names.get(rng.below(names.len().max(1))) {
                p.files.remove(name);
            }
        }
        4 => {
            // A rename: the content moves to another path.
            if let Some(name) = names.get(rng.below(names.len().max(1))) {
                let source = p.files.remove(name).unwrap();
                p.files
                    .insert(NAMES[rng.below(NAMES.len())].to_owned(), source);
            }
        }
        5 => {
            // A file loses or gets its lost record.
            if let Some(name) = names.get(rng.below(names.len().max(1))) {
                let f = p.files.get_mut(name).unwrap();
                f.lost = match f.lost {
                    Some(_) => None,
                    None => Some(["shadowed-file", "syntax-error"][rng.below(2)]),
                };
            }
        }
        6 => {
            // A file has no document, or a document again.
            if let Some(name) = names.get(rng.below(names.len().max(1))) {
                let f = p.files.get_mut(name).unwrap();
                f.document = !f.document;
                if !f.document && f.lost.is_none() {
                    f.lost = Some("syntax-error");
                }
            }
        }
        7 => {
            // The global parts of the run.
            p.diagnostics = (0..rng.below(4))
                .map(|n| format!("d{}", n + rng.below(2)))
                .collect();
            p.shards = (0..rng.below(3)).map(|n| format!("shard{n}")).collect();
            p.support = (0..rng.below(3)).map(|n| format!("support{n}")).collect();
        }
        _ => {
            // A change of one declaration only: the owner of a symbol moves.
            if let Some(name) = names.get(rng.below(names.len().max(1))) {
                let f = p.files.get_mut(name).unwrap();
                let symbol = rng.below(POOL.len() - 1);
                if let Some(at) = f.declares.iter().position(|d| *d == symbol) {
                    f.declares.remove(at);
                } else {
                    f.declares.push(symbol);
                }
            }
        }
    }
}

#[test]
fn a_run_of_random_edits_stays_equal_to_a_full_publish() {
    let mut incremental = 0;
    let mut steps = 0;
    for seed in 1..=6u64 {
        let mut rng = Rng(seed * 7919);
        let mut project = random_project(&mut rng, 6);
        let dir = tempfile::tempdir().unwrap();
        let mut layer = layer(dir.path());
        for round in 0..40u32 {
            let s = snapshot_of(&project, round);
            let what = format!("seed {seed} round {round}");
            let ran = publish_and_compare(&mut layer, &s, &what);
            incremental += usize::from(ran);
            steps += 1;
            mutate(&mut project, &mut rng);
        }
    }
    // The small projects stay below the limit of a small change: nearly every round after the
    // first one is incremental.
    assert!(incremental * 10 > steps * 8, "{incremental} of {steps}");
}

#[test]
fn a_large_change_publishes_in_full_and_still_equals_a_full_publish() {
    let mut rng = Rng(99);
    let mut project = Project::default();
    for n in 0..60 {
        project
            .files
            .insert(format!("m{n:02}.py"), random_source(&mut rng));
    }
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish_and_compare(&mut layer, &snapshot_of(&project, 0), "first");
    // One file: incremental.
    project.files.get_mut("m07.py").unwrap().version = 9;
    assert!(publish_and_compare(
        &mut layer,
        &snapshot_of(&project, 1),
        "one file"
    ));
    // Thirty files: a full publish.
    for n in 0..30 {
        project
            .files
            .get_mut(&format!("m{n:02}.py"))
            .unwrap()
            .version = 7;
    }
    assert!(!publish_and_compare(
        &mut layer,
        &snapshot_of(&project, 2),
        "thirty files"
    ));
    // Then a small change again.
    project.files.remove("m59.py");
    assert!(publish_and_compare(
        &mut layer,
        &snapshot_of(&project, 3),
        "one file gone"
    ));
}

#[test]
fn a_symbol_that_changes_owner_keeps_its_id_and_the_keys_of_other_files() {
    let mut project = Project::default();
    let user = Source {
        version: 0,
        declares: Vec::new(),
        kind: "Function",
        references: vec![Reference {
            target: Some(0),
            kind: 0,
            import: true,
        }],
        lost: None,
        document: true,
    };
    let owner = Source {
        declares: vec![0],
        references: Vec::new(),
        ..user.clone()
    };
    project.files.insert("a.py".into(), owner.clone());
    project.files.insert("b.py".into(), user);
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish_and_compare(&mut layer, &snapshot_of(&project, 0), "first");
    let id_of = |layer: &Metalayer| -> (i64, i64) {
        layer
            .db
            .query_row(
                "SELECT s.id, (SELECT id FROM reference WHERE file_id =
                               (SELECT id FROM file WHERE path = 'b.py'))
                 FROM symbol s WHERE s.symbol = 'g . . . p.a.'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    let before = id_of(&layer);
    // The declaration moves from a.py to c.py. b.py does not change.
    project.files.insert(
        "a.py".into(),
        Source {
            declares: Vec::new(),
            version: 1,
            ..owner.clone()
        },
    );
    project.files.insert("c.py".into(), owner.clone());
    assert!(publish_and_compare(
        &mut layer,
        &snapshot_of(&project, 1),
        "the owner moves"
    ));
    assert_eq!(id_of(&layer), before);
    // Nobody declares it: the symbol stays, as an unspecified symbol that b.py names.
    project.files.remove("c.py");
    assert!(publish_and_compare(
        &mut layer,
        &snapshot_of(&project, 2),
        "no owner"
    ));
    assert_eq!(id_of(&layer), before);
    let kind: String = layer
        .db
        .query_row(
            "SELECT kind FROM symbol WHERE symbol = 'g . . . p.a.'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kind, "Unspecified");
    // Nobody names it: the symbol goes.
    project.files.remove("b.py");
    assert!(publish_and_compare(
        &mut layer,
        &snapshot_of(&project, 3),
        "no mention"
    ));
    assert_eq!(count_symbols(&layer, "g . . . p.a."), 0);
}

fn count_symbols(layer: &Metalayer, name: &str) -> i64 {
    layer
        .db
        .query_row(
            "SELECT count(*) FROM symbol WHERE symbol = ?1",
            [name],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn a_failed_incremental_publish_keeps_the_previous_revision() {
    let mut project = random_project(&mut Rng(5), 4);
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer(dir.path());
    publish_scipped(&mut layer, &snapshot_of(&project, 0));
    let before = canonical(&layer);
    // A reference in an unknown file fails the publish.
    project.files.values_mut().for_each(|f| f.version += 1);
    let mut bad = snapshot_of(&project, 1);
    bad.references_mut().push(AnalysisReference {
        path: "none.py".into(),
        start: 0,
        end: 1,
        outcome: ReferenceOutcome::Resolved {
            target: "g . . . p.a.".into(),
            limit: None,
        },
        kind: None,
    });
    assert!(
        layer
            .publish(&bad.result, &PublishOptions::default())
            .is_err()
    );
    assert_eq!(canonical(&layer), before);
}
