//! What the core makes of the references of a pack: the outcomes, the counters, the trace, and
//! the SCIP occurrences.

use protobuf::Message;
use scip::types::{Index, SymbolRole};

use crate::pack::{LinePack, project};

#[test]
fn outcomes_counters_and_trace_lines_are_pinned() {
    let text = "decl head\nlocal head\nref b\ntag urgent\nskip gone\nref missing\nref b c\n";
    let (dir, mut request) = project(&[("a.txt", text), ("b.txt", "decl x\n"), ("c.txt", "")]);
    request.trace = Some(dir.path().join("trace.tsv"));
    let result = LinePack::default().analyze(&request);
    let report = result.report();
    // An exact local target, a file, and an outside symbol resolve.
    assert_eq!(report.references_resolved, 3);
    assert_eq!(report.references_external, 1);
    assert_eq!(report.references_ambiguous, 1);
    assert_eq!(report.references_unresolved, 2);
    let reasons: Vec<(&str, usize)> = report
        .unresolved_reasons
        .iter()
        .map(|(reason, n)| (reason.as_str(), *n))
        .collect();
    assert_eq!(reasons, [("no-path", 1), ("target-skipped", 1)]);

    result.write_trace().unwrap();
    let trace = std::fs::read_to_string(dir.path().join("trace.tsv")).unwrap();
    let (b, c) = ("scippy lines p . `b.txt`/", "scippy lines p . `c.txt`/");
    assert_eq!(
        trace.lines().collect::<Vec<_>>(),
        [
            "a.txt:2:0\tresolved\tscippy lines p . `a.txt`/head.",
            &format!("a.txt:3:0\tresolved\t{b}"),
            "a.txt:4:0\tresolved\tscippy lines tags . urgent/",
            "a.txt:5:0\tunresolved\ttarget-skipped",
            "a.txt:6:0\tunresolved\tno-path",
            &format!("a.txt:7:0\tambiguous\t{b} | {c}"),
        ]
    );
}

#[test]
fn the_index_holds_the_definitions_the_references_and_the_outside_symbols() {
    let (_dir, request) = project(&[
        ("a.txt", "decl head\nref b\ntag urgent\nref missing\n"),
        ("b.txt", "decl other\n"),
    ]);
    let result = LinePack::default().analyze(&request);
    let index = Index::parse_from_bytes(result.scip_bytes().unwrap()).unwrap();
    let paths: Vec<&str> = index.documents.iter().map(|d| &*d.relative_path).collect();
    assert_eq!(paths, ["a.txt", "b.txt"]);
    let (definitions, references): (Vec<_>, Vec<_>) = index.documents[0]
        .occurrences
        .iter()
        .partition(|o| o.symbol_roles & SymbolRole::Definition as i32 != 0);
    // The module and one key.
    assert_eq!(definitions.len(), 2);
    let names: Vec<&str> = references.iter().map(|o| &*o.symbol).collect();
    assert_eq!(
        names,
        ["scippy lines p . `b.txt`/", "scippy lines tags . urgent/"]
    );
    assert_eq!(index.external_symbols.len(), 1);
}
