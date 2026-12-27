//! The comparison of the stored facts with the files on the disk.

use std::path::PathBuf;

use scippy_model::{AnalysisInput, FileFacts, LossReason, sha256_hex};
use scippy_store::{FileState, Source, compare_file, file_state, input_state, source};

use crate::support::*;

const TEXT: &str = "x = 1\n";

/// A project root with `a.py`, and a directory outside it.
struct Disk {
    dir: tempfile::TempDir,
}

impl Disk {
    fn new() -> Self {
        let disk = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(disk.root()).unwrap();
        disk.write("a.py", TEXT);
        disk
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        std::fs::write(self.root().join(path), content).unwrap();
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.root().join(path)).unwrap();
    }

    fn mkdir(&self, path: &str) {
        std::fs::create_dir(self.root().join(path)).unwrap();
    }

    fn state(&self, file: &FileFacts) -> FileState {
        file_state(&self.root(), file).unwrap()
    }

    fn source(&self, file: &FileFacts) -> Source {
        source(&self.root(), file).unwrap()
    }
}

fn a() -> FileFacts {
    indexed("a.py", TEXT)
}

fn input(path: &str, sha256: Option<String>) -> AnalysisInput {
    AnalysisInput {
        path: path.into(),
        sha256,
    }
}

#[test]
fn a_file_is_ok_changed_or_missing() {
    let disk = Disk::new();
    assert_eq!(disk.state(&a()), FileState::Ok);
    assert_eq!(disk.source(&a()), Source::Verified(TEXT.into()));
    // The same size and other bytes.
    disk.write("a.py", "x = 2\n");
    assert_eq!(disk.state(&a()), FileState::Changed);
    assert_eq!(disk.source(&a()), Source::Changed);
    disk.write("a.py", "x = 22\n");
    assert_eq!(disk.state(&a()), FileState::Changed);
    disk.remove("a.py");
    assert_eq!(disk.state(&a()), FileState::Missing);
    assert_eq!(disk.source(&a()), Source::Missing);
}

#[test]
fn a_stored_size_that_differs_is_a_change() {
    let disk = Disk::new();
    let mut file = a();
    file.size = Some(1);
    assert_eq!(disk.state(&file), FileState::Changed);
    // The text comes with a check of the hash only.
    assert_eq!(disk.source(&file), Source::Verified(TEXT.into()));
    file.size = None;
    assert_eq!(disk.state(&file), FileState::Ok);
}

#[test]
fn a_file_without_a_hash_is_unchecked_and_its_source_is_not_verified() {
    let disk = Disk::new();
    let lost = lost("a.py", LossReason::SyntaxError);
    assert_eq!(disk.state(&lost), FileState::Unchecked);
    assert_eq!(disk.source(&lost), Source::Changed);
    disk.remove("a.py");
    assert_eq!(disk.state(&lost), FileState::Unchecked);
    assert_eq!(disk.source(&lost), Source::Missing);
}

#[test]
fn bytes_that_are_no_text_have_no_source() {
    let disk = Disk::new();
    let bytes = [0xff, 0xfe];
    disk.write("a.py", bytes);
    let mut file = a();
    file.sha256 = Some(sha256_hex(&bytes));
    file.size = Some(2);
    assert_eq!(disk.state(&file), FileState::Ok);
    assert_eq!(disk.source(&file), Source::Changed);
}

#[test]
fn a_large_file_is_hashed_to_its_end() {
    let disk = Disk::new();
    let mut bytes = vec![b'a'; 200_000];
    let hash = sha256_hex(&bytes);
    disk.write("big", &bytes);
    let path = disk.root().join("big");
    assert_eq!(compare_file(&path, None, &hash).unwrap(), FileState::Ok);
    *bytes.last_mut().unwrap() = b'b';
    disk.write("big", &bytes);
    assert_eq!(
        compare_file(&path, Some(200_000), &hash).unwrap(),
        FileState::Changed
    );
}

#[test]
fn a_directory_at_the_path_counts_as_a_missing_file() {
    let disk = Disk::new();
    disk.remove("a.py");
    disk.mkdir("a.py");
    assert_eq!(disk.state(&a()), FileState::Missing);
}

#[test]
fn a_directory_at_the_path_has_a_missing_source() {
    let disk = Disk::new();
    disk.remove("a.py");
    disk.mkdir("a.py");
    assert_eq!(disk.source(&a()), Source::Missing);
}

#[test]
fn a_file_below_a_former_directory_is_missing() {
    let disk = Disk::new();
    // `a.py` is a file, so nothing can exist below it.
    let below = indexed("a.py/b.py", TEXT);
    assert_eq!(disk.state(&below), FileState::Missing);
    assert_eq!(disk.source(&below), Source::Missing);
}

#[test]
fn a_support_file_is_ok_changed_or_missing() {
    let disk = Disk::new();
    let stored = input("a.py", Some(sha256_hex(TEXT.as_bytes())));
    let state = || input_state(&disk.root(), &stored).unwrap();
    assert_eq!(state(), FileState::Ok);
    disk.write("a.py", "other");
    assert_eq!(state(), FileState::Changed);
    disk.remove("a.py");
    assert_eq!(state(), FileState::Missing);
    disk.mkdir("a.py");
    assert_eq!(state(), FileState::Missing);
}

#[test]
fn a_support_file_that_appears_after_the_run_is_a_change() {
    let disk = Disk::new();
    let absent = input("tsconfig.json", None);
    let state = || input_state(&disk.root(), &absent).unwrap();
    assert_eq!(state(), FileState::Ok);
    disk.mkdir("tsconfig.json");
    assert_eq!(state(), FileState::Ok);
    std::fs::remove_dir(disk.root().join("tsconfig.json")).unwrap();
    disk.write("tsconfig.json", "{}");
    assert_eq!(state(), FileState::Changed);
}
