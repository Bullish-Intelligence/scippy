//! The merge of the pack outputs. The run merges them in registry order, so the order in which
//! the packs finish does not reach the output.

use super::PackOutput;
use super::run::PackResults;
use crate::emit::{Document, SymbolInfo};
use crate::error::ScippyError;
use crate::report::IndexReport;
use crate::snapshot::Capture;
use scippy_model::{ProjectRelativePath, SymbolId};
use std::collections::{BTreeMap, HashMap, HashSet, btree_map::Entry};

/// Order the results of the packs by pack position, whatever the order in which the packs
/// finished. The first error in that order wins. A pack with no result adds nothing.
pub(super) fn in_registry_order(mut results: PackResults) -> Result<Vec<PackOutput>, ScippyError> {
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

/// The documents and the external symbols of all packs.
pub(super) struct Merged {
    pub documents: Vec<Document>,
    /// The external symbols, in the order of their symbols.
    pub external_symbols: Vec<SymbolInfo>,
}

/// Merge `outputs`, which are in registry order, into the run.
///
/// - The report, the trace, and the capture of each pack join the run in that order.
/// - A definition stub extends the document of another pack. A stub with no document of its own
///   becomes a document.
/// - Two packs that produce one document path are an internal error.
/// - Two packs that give an external symbol with equal content merge it. Different content is an
///   internal error.
pub(super) fn merge_outputs(
    outputs: Vec<PackOutput>,
    report: &mut IndexReport,
    trace: &mut Vec<String>,
    capture: &mut Capture,
) -> Result<Merged, ScippyError> {
    let mut documents: Vec<Document> = Vec::new();
    let mut stubs: Vec<Document> = Vec::new();
    let mut paths: HashSet<String> = HashSet::new();
    let mut externals: BTreeMap<SymbolId, SymbolInfo> = BTreeMap::new();
    for output in outputs {
        let PackOutput {
            documents: own,
            stubs: own_stubs,
            external_symbols,
            report: own_report,
            trace: own_trace,
            capture: own_capture,
        } = output;
        for document in own {
            if !paths.insert(document.path.as_str().to_owned()) {
                return Err(ScippyError::DuplicateDocument {
                    path: document.path.as_str().to_owned(),
                });
            }
            documents.push(document);
        }
        stubs.extend(own_stubs);
        for (symbol, info) in external_symbols {
            match externals.entry(symbol) {
                Entry::Vacant(slot) => {
                    slot.insert(info);
                }
                Entry::Occupied(slot) if *slot.get() == info => {}
                Entry::Occupied(slot) => {
                    return Err(ScippyError::SymbolCollision {
                        symbol: slot.key().as_str().to_owned(),
                        detail: "two packs give the external symbol with different content"
                            .to_owned(),
                    });
                }
            }
        }
        report.merge(own_report);
        trace.extend(own_trace);
        capture.merge(own_capture);
    }
    merge_stubs(&mut documents, stubs);
    Ok(Merged {
        documents,
        external_symbols: externals.into_values().collect(),
    })
}

/// A stub defines a symbol in a file that another pack may own. Merge it into that document.
fn merge_stubs(documents: &mut Vec<Document>, stubs: Vec<Document>) {
    // The first document of a path takes the stubs of that path. The map finds it at once,
    // also a document that an earlier stub added.
    let mut position: HashMap<ProjectRelativePath, usize> = HashMap::with_capacity(documents.len());
    for (index, document) in documents.iter().enumerate() {
        position.entry(document.path.clone()).or_insert(index);
    }
    for stub in stubs {
        match position.get(&stub.path) {
            Some(&index) => {
                let own = &mut documents[index];
                own.occurrences.extend(stub.occurrences);
                own.symbols.extend(stub.symbols);
            }
            None => {
                position.insert(stub.path.clone(), documents.len());
                documents.push(stub);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::Occurrence;
    use scippy_model::{Diagnostic, ProjectRelativePath, Role, Severity, Stage, SymbolKind};

    /// A valid symbol with this name.
    fn sym(name: &str) -> SymbolId {
        SymbolId::parse(&format!("scippy . . . {name}.")).unwrap()
    }

    fn document(path: &str, language: &str, symbols: &[&str]) -> Document {
        Document {
            path: ProjectRelativePath::new(path).unwrap(),
            language: language.to_owned(),
            source: "".into(),
            occurrences: symbols
                .iter()
                .map(|s| Occurrence {
                    start_byte: 0,
                    end_byte: 0,
                    symbol: sym(s),
                    role: Role::Definition,
                })
                .collect(),
            symbols: Vec::new(),
            sites: Vec::new(),
        }
    }

    fn external(symbol: &str, name: &str) -> SymbolInfo {
        SymbolInfo {
            symbol: sym(symbol),
            kind: SymbolKind::Function,
            display_name: name.to_owned(),
            implements: Vec::new(),
            references: Vec::new(),
            decl: None,
        }
    }

    fn pack(paths: &[&str], diagnostic: &'static str) -> PackOutput {
        let mut output = PackOutput {
            documents: paths.iter().map(|p| document(p, "Python", &[])).collect(),
            ..Default::default()
        };
        output.report.declarations = paths.len();
        output.report.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage: Stage::Discover,
            file: None,
            range: None,
            code: diagnostic,
            message: String::new(),
        });
        output.trace.push(format!("{diagnostic} trace"));
        output
    }

    fn merged(outputs: Vec<PackOutput>) -> Result<(Merged, IndexReport, Vec<String>), ScippyError> {
        let mut report = IndexReport::default();
        let mut trace = Vec::new();
        let mut capture = Capture::default();
        let merged = merge_outputs(outputs, &mut report, &mut trace, &mut capture)?;
        Ok((merged, report, trace))
    }

    fn codes(report: &IndexReport) -> Vec<&'static str> {
        report.diagnostics.iter().map(|d| d.code).collect()
    }

    #[test]
    fn the_outputs_join_in_registry_order() {
        let outputs = vec![pack(&["a.py"], "first"), pack(&["b.md"], "second")];
        let (merged, report, trace) = merged(outputs).unwrap();
        let paths: Vec<_> = merged.documents.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(paths, ["a.py", "b.md"]);
        assert_eq!(codes(&report), ["first", "second"]);
        assert_eq!(report.declarations, 2);
        assert_eq!(trace, ["first trace", "second trace"]);
    }

    #[test]
    fn the_completion_order_does_not_change_the_merge() {
        let results = |order: &[usize]| {
            let packs = [
                pack(&["a.py"], "first"),
                pack(&["b.md"], "second"),
                pack(&["c.rs"], "third"),
            ];
            let mut packs: Vec<Option<PackOutput>> = packs.into_iter().map(Some).collect();
            order
                .iter()
                .map(|&i| (i, Ok(packs[i].take().unwrap())))
                .collect::<Vec<_>>()
        };
        let in_order = in_registry_order(results(&[0, 1, 2])).unwrap();
        let reversed = in_registry_order(results(&[2, 1, 0])).unwrap();
        let (one, one_report, one_trace) = merged(in_order).unwrap();
        let (two, two_report, two_trace) = merged(reversed).unwrap();
        let paths = |m: &Merged| -> Vec<String> {
            m.documents
                .iter()
                .map(|d| d.path.as_str().to_owned())
                .collect()
        };
        assert_eq!(paths(&one), paths(&two));
        assert_eq!(codes(&one_report), codes(&two_report));
        assert_eq!(one_trace, two_trace);
    }

    #[test]
    fn an_empty_pack_adds_nothing() {
        let outputs = vec![
            PackOutput::default(),
            pack(&["a.py"], "only"),
            PackOutput::default(),
        ];
        let (merged, report, _) = merged(outputs).unwrap();
        assert_eq!(merged.documents.len(), 1);
        assert_eq!(codes(&report), ["only"]);
    }

    #[test]
    fn the_first_failed_pack_in_registry_order_wins() {
        let failure = |pack: &'static str| ScippyError::Pack {
            pack,
            reason: "failed".to_owned(),
        };
        let results = vec![
            (3, Err(failure("late"))),
            (1, Ok(pack(&["a.py"], "fine"))),
            (2, Err(failure("early"))),
        ];
        match in_registry_order(results) {
            Err(ScippyError::Pack { pack, .. }) => assert_eq!(pack, "early"),
            other => panic!(
                "expected the first failure, got {:?}",
                other.map(|o| o.len())
            ),
        }
    }

    #[test]
    fn a_pack_with_skipped_files_still_merges_its_report() {
        let mut skipping = PackOutput::default();
        skipping.report.files_skipped = 2;
        let (_, report, _) = merged(vec![pack(&["a.py"], "ok"), skipping]).unwrap();
        assert_eq!(report.files_skipped, 2);
    }

    #[test]
    fn a_failed_pack_gives_its_error_and_no_merge() {
        // A pack that fails returns an `Err`, not an output. The error reaches the caller whole,
        // and the outputs of the other packs are not merged.
        let results = vec![
            (0, Ok(pack(&["a.py"], "first"))),
            (
                1,
                Err(ScippyError::Pack {
                    pack: "broken",
                    reason: "its query does not compile".to_owned(),
                }),
            ),
            (2, Ok(pack(&["c.rs"], "third"))),
        ];
        let Err(ScippyError::Pack { pack, reason }) = in_registry_order(results) else {
            panic!("a failed pack must fail the merge");
        };
        assert_eq!(pack, "broken");
        assert_eq!(reason, "its query does not compile");
    }

    #[test]
    fn two_packs_with_one_document_path_are_an_internal_error() {
        let outputs = vec![pack(&["a.py"], "first"), pack(&["a.py"], "second")];
        match merged(outputs) {
            Err(ScippyError::DuplicateDocument { path }) => assert_eq!(path, "a.py"),
            other => panic!("expected a duplicate document, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn a_stub_extends_the_document_of_another_pack() {
        let mut notes = PackOutput::default();
        notes.stubs.push(document("a.py", "", &["stub"]));
        notes.stubs.push(document("new.py", "", &["other"]));
        let (merged, _, _) = merged(vec![pack(&["a.py"], "code"), notes]).unwrap();
        let paths: Vec<_> = merged.documents.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(paths, ["a.py", "new.py"]);
        assert_eq!(merged.documents[0].occurrences.len(), 1);
        assert_eq!(merged.documents[0].language, "Python");
    }

    /// The merge of the stubs as it was: one search of all documents for each stub.
    fn merge_stubs_by_search(documents: &mut Vec<Document>, stubs: Vec<Document>) {
        for stub in stubs {
            match documents.iter_mut().find(|d| d.path == stub.path) {
                Some(own) => {
                    own.occurrences.extend(stub.occurrences);
                    own.symbols.extend(stub.symbols);
                }
                None => documents.push(stub),
            }
        }
    }

    #[test]
    fn the_stub_merge_gives_the_result_of_the_search_for_each_stub() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..100 {
            let path = |n: u64| format!("p{}.md", n % 12);
            // The documents have distinct paths, as the merge of the packs guarantees.
            let own: Vec<Document> = (0..12)
                .filter(|_| next() % 2 == 0)
                .map(|n| document(&path(n), "Markdown", &["own"]))
                .collect();
            // Stubs name a path of a document, a new path, or a path that an earlier stub added.
            let stubs: Vec<Document> = (0..(next() % 40))
                .map(|k| {
                    let symbol = format!("s{round}-{k}");
                    document(&path(next()), "Markdown", &[symbol.as_str()])
                })
                .collect();
            let mut expected = own.clone();
            merge_stubs_by_search(&mut expected, stubs.clone());
            let mut actual = own;
            merge_stubs(&mut actual, stubs);
            assert_eq!(
                format!("{actual:?}"),
                format!("{expected:?}"),
                "round {round}"
            );
        }
    }

    #[test]
    fn two_stubs_of_one_new_path_make_one_document() {
        let mut notes = PackOutput::default();
        notes.stubs.push(document("new.md", "Markdown", &["one"]));
        notes.stubs.push(document("new.md", "Markdown", &["two"]));
        let (merged, _, _) = merged(vec![notes]).unwrap();
        assert_eq!(merged.documents.len(), 1);
        assert_eq!(merged.documents[0].occurrences.len(), 2);
    }

    #[test]
    fn an_external_symbol_with_equal_content_merges() {
        let mut one = PackOutput::default();
        one.external_symbols.insert(sym("x"), external("x", "same"));
        let mut two = PackOutput::default();
        two.external_symbols.insert(sym("x"), external("x", "same"));
        let (merged, _, _) = merged(vec![one, two]).unwrap();
        assert_eq!(merged.external_symbols.len(), 1);
    }

    #[test]
    fn an_external_symbol_with_different_content_is_an_internal_error() {
        let mut one = PackOutput::default();
        one.external_symbols
            .insert(sym("x"), external("x", "first"));
        let mut two = PackOutput::default();
        two.external_symbols
            .insert(sym("x"), external("x", "second"));
        match merged(vec![one, two]) {
            Err(ScippyError::SymbolCollision { symbol, .. }) => {
                assert_eq!(symbol, "scippy . . . x.")
            }
            other => panic!("expected a collision, got {:?}", other.map(|_| ())),
        }
    }
}
