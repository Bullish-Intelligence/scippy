//! The questions of a reader.

use scippy_model::{
    AnalysisDiagnostic, BaseKind, EdgeKind, Kind, LossReason, Outcome, ReferenceUse, Severity,
    Snapshot, Stage, Target,
};
use scippy_store::{EdgeQuery, Facts, Relation, RelationQuery};

use crate::support::*;

type Row<'a> = (&'a str, &'a str, ReferenceUse, usize, usize);

fn rows<'a>(relations: &[Relation<'a>]) -> Vec<Row<'a>> {
    relations
        .iter()
        .map(|r| (r.path, r.target.symbol, r.usage, r.supports, r.limited))
        .collect()
}

/// Two files that depend on an external symbol and on a global function of a third file.
fn graph() -> Facts {
    let mut s = empty();
    s.entities = vec![entity("g . . . m().", 2)];
    s.outside = vec![outside("g . . . a."), outside("g . . . z.")];
    s.outside[1].name = "zed".into();
    let (m, a, z) = (local_entity(0), external(0), external(1));
    let mut first = indexed("a.py", "a");
    first.references = vec![
        used(ReferenceUse::Use, 1, z),
        used(ReferenceUse::Use, 2, m),
        used(ReferenceUse::Import, 3, m),
        limited(4, m),
        used(ReferenceUse::Use, 5, a),
        used(ReferenceUse::Link, 6, a),
        used(ReferenceUse::Embed, 7, a),
    ];
    let mut second = indexed("b.py", "b");
    second.references = vec![used(ReferenceUse::Use, 1, m)];
    s.files = vec![first, second, indexed("c.py", "c")];
    s.canonicalize();
    facts_of(&s)
}

const ALL: [Row<'static>; 7] = [
    ("a.py", "g . . . a.", ReferenceUse::Embed, 1, 0),
    ("a.py", "g . . . a.", ReferenceUse::Link, 1, 0),
    ("a.py", "g . . . a.", ReferenceUse::Use, 1, 0),
    ("a.py", "g . . . m().", ReferenceUse::Import, 1, 0),
    ("a.py", "g . . . m().", ReferenceUse::Use, 2, 1),
    ("a.py", "g . . . z.", ReferenceUse::Use, 1, 0),
    ("b.py", "g . . . m().", ReferenceUse::Use, 1, 0),
];

#[test]
fn relations_group_by_file_target_and_kind_in_that_order() {
    let facts = graph();
    assert_eq!(rows(&facts.relations(&RelationQuery::default())), ALL);
}

#[test]
fn relations_drop_definitions_local_targets_and_open_outcomes() {
    let facts = facts_of(&rich());
    assert_eq!(
        rows(&facts.relations(&RelationQuery::default())),
        [
            ("a.py", "g . . . ext.", ReferenceUse::Import, 1, 0),
            ("a.py", "g . . . f().", ReferenceUse::Use, 2, 1),
        ]
    );
}

#[test]
fn supports_are_the_references_behind_the_relations() {
    let facts = facts_of(&rich());
    let starts: Vec<_> = facts
        .supports(facts.file("a.py").unwrap())
        .map(|(r, _)| r.span.start)
        .collect();
    assert_eq!(starts, [14, 22, 30]);
    assert_eq!(facts.supports(facts.file("b.py").unwrap()).count(), 0);
}

#[test]
fn each_relation_filter_keeps_its_rows() {
    let facts = graph();
    let keep = |q: RelationQuery<'_>, wanted: &dyn Fn(&Row<'_>) -> bool| {
        let want: Vec<_> = ALL.into_iter().filter(|r| wanted(r)).collect();
        assert_eq!(rows(&facts.relations(&q)), want, "{q:?}");
    };
    let q = RelationQuery::default;
    keep(
        RelationQuery {
            path: Some("b.py"),
            ..q()
        },
        &|r| r.0 == "b.py",
    );
    keep(
        RelationQuery {
            path: Some("none.py"),
            ..q()
        },
        &|_| false,
    );
    keep(
        RelationQuery {
            target: Some(("g . . . m().", None)),
            ..q()
        },
        &|r| r.1 == "g . . . m().",
    );
    keep(
        RelationQuery {
            target: Some(("g . . . none.", None)),
            ..q()
        },
        &|_| false,
    );
    keep(
        RelationQuery {
            target_name: Some("zed"),
            ..q()
        },
        &|r| r.1 == "g . . . z.",
    );
    keep(
        RelationQuery {
            target_name: Some("ze"),
            ..q()
        },
        &|_| false,
    );
    keep(
        RelationQuery {
            kinds: vec![ReferenceUse::Import, ReferenceUse::Embed],
            ..q()
        },
        &|r| matches!(r.2, ReferenceUse::Import | ReferenceUse::Embed),
    );
    keep(
        RelationQuery {
            kinds: vec![ReferenceUse::Definition],
            ..q()
        },
        &|_| false,
    );
    keep(
        RelationQuery {
            external: Some(true),
            ..q()
        },
        &|r| r.1 != "g . . . m().",
    );
    keep(
        RelationQuery {
            external: Some(false),
            ..q()
        },
        &|r| r.1 == "g . . . m().",
    );
    keep(
        RelationQuery {
            path: Some("a.py"),
            kinds: vec![ReferenceUse::Use],
            external: Some(false),
            ..q()
        },
        &|r| (r.0, r.1, r.2) == ("a.py", "g . . . m().", ReferenceUse::Use),
    );
}

#[test]
fn a_local_target_has_no_relations() {
    let facts = facts_of(&rich());
    let q = RelationQuery {
        target: Some(("local 0", Some("a.py"))),
        ..Default::default()
    };
    assert!(facts.relations(&q).is_empty());
}

/// Edges in an order that is not the sorted one.
fn edge_snapshot() -> Snapshot {
    let mut s = empty();
    s.entities = vec![
        entity("g . . . B#", 0),
        entity("g . . . C#", 0),
        entity("local 0", 1),
    ];
    s.outside = vec![outside("g . . . A#")];
    let (b, c, local, a) = (
        local_entity(0),
        local_entity(1),
        local_entity(2),
        external(0),
    );
    s.files = vec![indexed("a.py", "a"), indexed("b.py", "b")];
    let inherit = |file, span, from, to| {
        let mut e = edge(EdgeKind::Inheritance, file, span, Outcome::resolved(to));
        e.from = from;
        e
    };
    let link = |file, span, to, state| {
        let mut e = edge(EdgeKind::Link, file, Some(span), to);
        e.link = link_state(state);
        e
    };
    s.edges = vec![
        inherit(1, None, None, local),
        link(0, (5, 9), ambiguous(a, b), "ambiguous"),
        inherit(0, Some((5, 9)), Some(c), a),
        inherit(0, Some((5, 9)), Some(b), b),
        inherit(0, Some((5, 9)), Some(b), a),
        inherit(0, Some((5, 9)), None, c),
        link(0, (1, 2), Outcome::resolved(b), "resolved"),
        link(
            0,
            (7, 8),
            Outcome::Unresolved { reason: "r".into() },
            "missing",
        ),
        edge(EdgeKind::Override, 0, None, Outcome::resolved(b)),
    ];
    s.canonicalize();
    s
}

/// The kind, the start, the source, and the target of each edge.
type EdgeRow<'a> = (
    &'a str,
    EdgeKind,
    Option<u32>,
    Option<&'a str>,
    Option<&'a str>,
);

fn edge_rows<'a>(facts: &'a Facts, q: &EdgeQuery<'_>) -> Vec<EdgeRow<'a>> {
    let name = |t: Option<Target>| t.map(|t| facts.symbol(t).symbol);
    facts
        .edges(q)
        .into_iter()
        .map(|e| {
            (
                facts.path(e.file),
                e.kind,
                e.span.map(|s| s.start),
                name(e.from),
                name(e.to.target().copied()),
            )
        })
        .collect()
}

#[test]
fn edges_sort_by_path_span_kind_source_and_target() {
    use EdgeKind::{Inheritance, Link, Override};
    let (a, b, c) = ("g . . . A#", "g . . . B#", "g . . . C#");
    let facts = facts_of(&edge_snapshot());
    assert_eq!(
        edge_rows(&facts, &EdgeQuery::default()),
        [
            ("a.py", Override, None, None, Some(b)),
            ("a.py", Link, Some(1), None, Some(b)),
            ("a.py", Inheritance, Some(5), None, Some(c)),
            ("a.py", Inheritance, Some(5), Some(b), Some(a)),
            ("a.py", Inheritance, Some(5), Some(b), Some(b)),
            ("a.py", Inheritance, Some(5), Some(c), Some(a)),
            ("a.py", Link, Some(5), None, None),
            ("a.py", Link, Some(7), None, None),
            ("b.py", Inheritance, None, None, Some("local 0")),
        ]
    );
}

#[test]
fn each_edge_filter_keeps_its_edges() {
    let facts = facts_of(&edge_snapshot());
    let all = edge_rows(&facts, &EdgeQuery::default());
    let keep = |q: EdgeQuery<'_>, wanted: &[usize]| {
        let want: Vec<_> = wanted.iter().map(|i| all[*i]).collect();
        assert_eq!(edge_rows(&facts, &q), want, "{q:?}");
    };
    let q = EdgeQuery::default;
    keep(
        EdgeQuery {
            kinds: vec![EdgeKind::Link, EdgeKind::Override],
            ..q()
        },
        &[0, 1, 6, 7],
    );
    keep(
        EdgeQuery {
            kinds: vec![EdgeKind::Alias],
            ..q()
        },
        &[],
    );
    keep(
        EdgeQuery {
            path: Some("b.py"),
            ..q()
        },
        &[8],
    );
    // The ambiguous link names B as a candidate only, so it has no target.
    keep(
        EdgeQuery {
            target: Some(("g . . . B#", None)),
            ..q()
        },
        &[0, 1, 4],
    );
    keep(
        EdgeQuery {
            target: Some(("local 0", Some("b.py"))),
            ..q()
        },
        &[8],
    );
    keep(
        EdgeQuery {
            target: Some(("local 0", Some("a.py"))),
            ..q()
        },
        &[],
    );
    keep(
        EdgeQuery {
            target: Some(("g . . . none.", None)),
            ..q()
        },
        &[],
    );
    keep(
        EdgeQuery {
            state: Some("missing"),
            ..q()
        },
        &[7],
    );
    keep(
        EdgeQuery {
            state: Some("ambiguous"),
            ..q()
        },
        &[6],
    );
    keep(
        EdgeQuery {
            kinds: vec![EdgeKind::Inheritance],
            path: Some("a.py"),
            target: Some(("g . . . A#", None)),
            ..q()
        },
        &[3, 5],
    );
}

fn diagnostic(severity: Severity) -> AnalysisDiagnostic {
    AnalysisDiagnostic {
        severity,
        stage: Stage::Discover,
        file: None,
        range: None,
        code: "c".into(),
        message: "m".into(),
    }
}

#[test]
fn counts_hold_every_key_with_zero() {
    let facts = facts_of(&empty());
    let counts = facts.counts();
    assert_eq!(counts.symbols, 0);
    let keys = |map: &std::collections::BTreeMap<&str, usize>| {
        assert!(map.values().all(|n| *n == 0), "{map:?}");
        map.keys().map(|k| k.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(
        keys(&counts.files),
        ["failed", "indexed", "shadowed", "skipped"]
    );
    assert_eq!(
        keys(&counts.references),
        ["ambiguous", "bounded", "resolved", "unresolved"]
    );
    assert_eq!(
        keys(&counts.edges),
        [
            "alias",
            "embed",
            "import",
            "inheritance",
            "link",
            "override"
        ]
    );
    assert_eq!(keys(&counts.diagnostics), ["error", "info", "warning"]);
}

#[test]
fn counts_follow_the_facts() {
    let mut s = rich();
    s.files.push(lost("c.py", LossReason::SyntaxError));
    s.files.push(lost("d.py", LossReason::ShadowedFile));
    s.files.push(lost("e.py", LossReason::FileTooLarge));
    s.diagnostics = vec![
        diagnostic(Severity::Error),
        diagnostic(Severity::Info),
        diagnostic(Severity::Info),
    ];
    let facts = facts_of(&s);
    let counts = facts.counts();
    assert_eq!(counts.symbols, 4);
    let values =
        |map: &std::collections::BTreeMap<&str, usize>| map.values().copied().collect::<Vec<_>>();
    // The values are in the order of the keys.
    assert_eq!(values(&counts.files), [1, 2, 1, 1]);
    assert_eq!(values(&counts.references), [1, 1, 6, 1]);
    assert_eq!(values(&counts.edges), [0, 0, 1, 0, 0, 0]);
    assert_eq!(values(&counts.diagnostics), [1, 2, 0]);
}

#[test]
fn a_local_symbol_in_two_files_stays_two_symbols() {
    let facts = facts_of(&rich());
    let a = facts.find("local 0", Some("a.py")).unwrap();
    let b = facts.find("local 0", Some("b.py")).unwrap();
    assert_ne!(a, b);
    for (target, path) in [(a, "a.py"), (b, "b.py")] {
        let symbol = facts.symbol(target);
        assert_eq!(symbol.file, Some(path));
        assert_eq!(symbol.defined_in, Some(path));
    }
    assert_eq!(facts.find("local 0", None), None);
    assert_eq!(facts.find("local 0", Some("c.py")), None);
}

#[test]
fn a_global_symbol_is_found_without_a_file() {
    let facts = facts_of(&rich());
    let target = facts.find("g . . . f().", None).unwrap();
    let symbol = facts.symbol(target);
    assert_eq!(
        (symbol.kind, symbol.name, symbol.file, symbol.defined_in),
        ("Function", "f().", None, Some("a.py"))
    );
    assert_eq!(facts.find("g . . . f().", Some("a.py")), None);
    assert_eq!(facts.find("g . . . none.", None), None);
}

#[test]
fn an_external_symbol_without_a_record_has_no_name_and_no_file() {
    let facts = facts_of(&rich());
    let symbol = facts.symbol(facts.find("g . . . ext.", None).unwrap());
    assert_eq!(
        (symbol.kind, symbol.name, symbol.file, symbol.defined_in),
        ("Unspecified", "", None, None)
    );
}

#[test]
fn the_kind_of_a_symbol_is_the_label() {
    let mut s = one("t");
    s.outside[0].kind = Kind::new(BaseKind::Class).with_label("Protocol");
    let facts = facts_of(&s);
    assert_eq!(facts.symbol(external(0)).kind, "Protocol");
}

#[test]
fn a_file_is_found_by_its_exact_path() {
    let facts = facts_of(&rich());
    assert_eq!(facts.file("b.py").unwrap().path, "b.py");
    assert!(facts.file("c.py").is_none());
    assert!(facts.file("B.py").is_none());
}
