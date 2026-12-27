//! `analyze` returns one result and writes no output. The caller encodes and writes.

use scippy_core::{LossReason, PreparedWorkspace, analyze};
use scippy_model::FileStatus;

use crate::pack::{LinePack, project};

#[test]
fn analysis_writes_no_file() {
    let (dir, mut request) = project(&[("a.txt", "decl x\n")]);
    request.trace = Some(dir.path().join("trace.tsv"));
    let result = LinePack::default().analyze(&request);
    assert!(!request.output.exists());
    assert!(!dir.path().join("trace.tsv").exists());
    assert_eq!(result.report().files_discovered, 1);
}

#[test]
fn a_file_that_the_pack_leaves_out_is_lost_with_the_reason_of_the_pack() {
    let (_dir, request) = project(&[("a.txt", "decl x\n"), ("b.txt", "lose\n")]);
    let result = LinePack::default().analyze(&request);
    let snapshot = result.snapshot();
    let statuses: Vec<_> = snapshot.files.iter().map(|f| f.status).collect();
    assert_eq!(
        statuses,
        [
            FileStatus::Indexed,
            FileStatus::Lost(LossReason::SyntaxError)
        ]
    );
    assert!(!snapshot.input_complete());
    assert!(snapshot.analysis_exact());
    // The pack and the core lose the file once.
    assert_eq!(snapshot.losses.len(), 1);
    let report = result.report();
    assert_eq!((report.files_indexed, report.files_skipped), (1, 1));
    assert_eq!(report.lost_files.len(), 1);
}

#[test]
fn one_workspace_gives_equal_facts_and_equal_bytes_each_time() {
    let (dir, request) = project(&[("a.txt", "decl x\nlocal x\nref b\n"), ("b.txt", "")]);
    let pack = LinePack::default();
    let workspace = PreparedWorkspace::new(&request, &[&pack]).unwrap();
    let first = analyze(&workspace).unwrap();
    // The workspace keeps the text that the first analysis read.
    std::fs::write(dir.path().join("b.txt"), "decl y\n").unwrap();
    let second = analyze(&workspace).unwrap();
    assert_eq!(first.snapshot().entities, second.snapshot().entities);
    assert_eq!(first.scip_bytes().unwrap(), second.scip_bytes().unwrap());
}
