//! A file that changes while the run works keeps its facts from the first read. The run reads
//! each file once. At the end it reports the file as stale.

use scippy_model::sha256_hex;

use crate::pack::{LinePack, Settings, project};

#[test]
fn a_file_that_changes_during_the_run_keeps_its_first_content_and_is_stale() {
    let (dir, request) = project(&[("moving.txt", "decl one\n"), ("steady.txt", "decl two\n")]);
    let pack = LinePack::new(Settings {
        writes: Some(dir.path().join("moving.txt")),
        ..Settings::default()
    });
    let result = pack.analyze(&request);
    let (snapshot, report) = (result.snapshot(), result.report());

    // The pack got the first content, and the run kept both files.
    let seen = pack.seen.lock().unwrap().clone();
    assert!(seen.contains(&("moving.txt".to_owned(), "decl one\n".to_owned())));
    assert_eq!((report.files_indexed, report.files_skipped), (2, 0));
    let [moving, steady] = &snapshot.files[..] else {
        panic!("two files: {:?}", snapshot.files);
    };
    assert_eq!(moving.path.as_str(), "moving.txt");
    let first = sha256_hex(b"decl one\n");
    assert_eq!(moving.sha256.as_deref(), Some(first.as_str()));
    assert!(moving.stale);
    assert!(!steady.stale);
    assert_eq!(report.stale_files, ["moving.txt"]);
    // The file is not lost: the input stays complete.
    assert!(snapshot.input_complete(), "{:?}", snapshot.diagnostics);
    let diagnostic = snapshot
        .diagnostics
        .iter()
        .find(|d| d.code == "stale-file")
        .expect("a diagnostic");
    assert_eq!(diagnostic.file.as_deref(), Some("moving.txt"));
    // The SCIP index holds the document.
    let bytes = result.scip_bytes().unwrap();
    assert!(bytes.windows(10).any(|w| w == b"moving.txt"));
}
