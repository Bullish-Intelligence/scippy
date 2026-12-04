//! `analyze` returns one result and writes no output. The caller encodes and writes.

use std::path::Path;

use scippy_core::{IndexRequest, LanguagePack, PreparedWorkspace, ReferenceOutcome, analyze};

struct StubPack;

impl LanguagePack for StubPack {
    fn id(&self) -> &'static str {
        "stub"
    }

    fn scip_language(&self) -> &'static str {
        "Stub"
    }

    fn accepts(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "stub")
    }
}

fn project() -> (tempfile::TempDir, IndexRequest) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.stub"), "x\n").unwrap();
    let request = IndexRequest::new(&root, dir.path().join("index.scip"));
    (dir, request)
}

#[test]
fn analysis_writes_no_file() {
    let (_dir, request) = project();
    let workspace = PreparedWorkspace::new(&request, &[&StubPack]).unwrap();
    let result = analyze(&workspace, None).unwrap();
    assert!(!request.output.exists());
    assert_eq!(result.report().files_discovered, 1);
}

#[test]
fn a_result_with_lost_input_is_still_a_result() {
    // The stub pack has no engine, so its file is skipped. That is lost input.
    let (_dir, request) = project();
    let workspace = PreparedWorkspace::new(&request, &[&StubPack]).unwrap();
    let result = analyze(&workspace, None).unwrap();
    assert!(!result.input_complete());
    assert!(result.analysis_exact());
    assert_eq!(result.lost_files().len(), 1);
    assert_eq!(result.lost_input().len(), 1);
}

#[test]
fn the_flags_follow_the_content_and_the_report_stays_out_of_equality() {
    let (_dir, request) = project();
    let workspace = PreparedWorkspace::new(&request, &[&StubPack]).unwrap();
    let first = analyze(&workspace, None).unwrap();
    let second = analyze(&workspace, None).unwrap();
    assert!(first == second);
    // Counters and timings never enter the equality.
    assert_eq!(first.report().files_indexed, second.report().files_indexed);
    let bounded = first
        .references()
        .iter()
        .filter(|r| matches!(r.outcome, ReferenceOutcome::Bounded { .. }))
        .count();
    assert_eq!(first.bounded_references(), bounded);
    assert_eq!(first.analysis_exact(), bounded == 0);
    // Equal results encode to equal bytes: the encoder reads the result and nothing else.
    assert_eq!(first.encode_scip().unwrap(), second.encode_scip().unwrap());
}
