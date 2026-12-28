//! The comparison of the stored facts with the files on the disk.

use std::fmt::Write;
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::Path;

use scippy_model::{AnalysisInput, FileFacts, PathProbe, sha256_hex};
use sha2::{Digest, Sha256};

use crate::error::StoreError;

/// What a file on disk is, compared with the size and the SHA-256 that a run stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    /// The file exists, and its size and hash equal the stored values.
    Ok,
    /// The file exists with another size or another hash.
    Changed,
    /// The file does not exist.
    Missing,
    /// The run stored no hash for the file, so nothing can be compared.
    Unchecked,
}

/// The text of a source file, checked against the stored hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The file has the stored SHA-256.
    Verified(String),
    /// The file exists and has other bytes.
    Changed,
    /// The file does not exist.
    Missing,
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> StoreError + '_ {
    |source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The error says that no file is at the path: nothing, or a folder of the path is a file now.
fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::IsADirectory
    )
}

/// Compare the file at `path` with a stored size and a stored SHA-256.
///
/// The function compares the size first, and hashes the content only when the sizes agree.
/// It hashes in a stream and never holds the whole file. A stored size of `None` skips the
/// size test. A file that is not a regular file counts as missing.
pub fn compare_file(path: &Path, size: Option<u64>, sha256: &str) -> Result<FileState, StoreError> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if is_missing(&e) => return Ok(FileState::Missing),
        Err(e) => return Err(at(path)(e)),
    };
    let meta = file.metadata().map_err(at(path))?;
    if !meta.is_file() {
        return Ok(FileState::Missing);
    }
    if size.is_some_and(|size| size != meta.len()) {
        return Ok(FileState::Changed);
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(at(path))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    let digest = hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        });
    Ok(if digest == sha256 {
        FileState::Ok
    } else {
        FileState::Changed
    })
}

/// Compare a file of the facts with the disk.
pub fn file_state(root: &Path, file: &FileFacts) -> Result<FileState, StoreError> {
    let Some(sha256) = file.sha256.as_deref() else {
        return Ok(FileState::Unchecked);
    };
    let path = root.join(file.path.as_str());
    compare_file(&path, file.size, sha256)
}

/// Compare a support file with the disk. A file that the run could not read, as one that did not
/// exist, is `Ok` while it still cannot be read, and `Changed` once it can.
pub fn input_state(root: &Path, input: &AnalysisInput) -> Result<FileState, StoreError> {
    let path = root.join(&input.path);
    match input.sha256.as_deref() {
        Some(sha256) => compare_file(&path, None, sha256),
        None if path.is_file() && File::open(&path).is_ok() => Ok(FileState::Changed),
        None => Ok(FileState::Ok),
    }
}

/// Compare a path that the run only looked for. It is `Missing` when the entry is gone, and
/// `Changed` when it appeared.
pub fn probe_state(root: &Path, probe: &PathProbe) -> FileState {
    match (probe.exists, PathProbe::entry(root, &probe.path).is_some()) {
        (true, false) => FileState::Missing,
        (false, true) => FileState::Changed,
        _ => FileState::Ok,
    }
}

/// Read the text of a file again, and check it against the stored hash. A file without a
/// stored hash counts as changed: nothing tells that the text is the one of the facts.
pub fn source(root: &Path, file: &FileFacts) -> Result<Source, StoreError> {
    let path = root.join(file.path.as_str());
    match std::fs::read(&path) {
        Ok(bytes) if file.sha256.as_deref() == Some(&sha256_hex(&bytes)) => {
            Ok(String::from_utf8(bytes).map_or(Source::Changed, Source::Verified))
        }
        Ok(_) => Ok(Source::Changed),
        Err(e) if is_missing(&e) => Ok(Source::Missing),
        Err(e) => Err(at(&path)(e)),
    }
}
