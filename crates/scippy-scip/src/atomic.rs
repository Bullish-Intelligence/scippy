//! Write a file through a temporary file and a rename.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::ScipError;

/// How many temporary names `write_atomic` tries before it gives up.
const TEMP_ATTEMPTS: u32 = 64;

/// Count the temporary names of this process, so that two writes never pick one name.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The name of a temporary file: `.scippy-tmp-<process id>-<count>`.
///
/// The name holds no part of the output name, so its length does not depend on the output name.
/// An output name of 255 bytes, the limit of most file systems, still works.
fn temp_name(count: u64) -> String {
    format!(".scippy-tmp-{}-{count}", std::process::id())
}

/// Write `bytes` to `path` through a temporary file in the same folder and a rename.
///
/// The write goes to the temporary file first. The rename then puts the complete file at `path`,
/// and the call syncs the folder, so the rename survives a crash. A failure leaves no truncated
/// file at `path`. An error names the temporary file when the failure belongs to it.
///
/// A kill between the creation of the temporary file and the rename leaves that file in the
/// folder. The run does not clean it up. Process ids are not reused soon, so a later run never
/// picks the same name. Delete a file named `.scippy-tmp-*` by hand when no `scippy` process
/// runs in that folder.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ScipError> {
    write_atomic_with(path, bytes, || TEMP_COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn write_atomic_with(
    path: &Path,
    bytes: &[u8],
    next_count: impl FnMut() -> u64,
) -> Result<(), ScipError> {
    if path.file_name().is_none() {
        return Err(ScipError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::other("output path has no file name"),
        });
    }
    // `create_new` makes the file this call owns. Only an owned file gets removed.
    let (file, temp) = create_temp(path, next_count)?;
    let on_temp = |source| ScipError::Io {
        path: temp.clone(),
        source,
    };
    let written = write_temp(file, bytes).map_err(on_temp).and_then(|()| {
        fs::rename(&temp, path).map_err(|e| {
            // The rename can fail because of the target. Name both paths.
            on_temp(std::io::Error::new(
                e.kind(),
                format!("cannot rename it to {}: {e}", path.display()),
            ))
        })
    });
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_parent(path)
}

/// Write, flush, and sync a new temporary file, and close it.
fn write_temp(mut file: fs::File, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)?;
    file.flush()?;
    file.sync_all()
}

/// Sync the folder of `path`, so that a rename in it survives a crash.
fn sync_parent(path: &Path) -> Result<(), ScipError> {
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    sync_folder(folder).map_err(|source| ScipError::Io {
        path: folder.to_path_buf(),
        source,
    })
}

#[cfg(unix)]
fn sync_folder(folder: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;
    match fs::File::open(folder).and_then(|handle| handle.sync_all()) {
        // Some file systems cannot sync a folder. The rename is done, so go on.
        Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => Ok(()),
        other => other,
    }
}

/// Other systems have no portable way to sync a folder.
#[cfg(not(unix))]
fn sync_folder(_folder: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Create a new temporary file next to `path`. Never open an existing file. An error names the
/// temporary path that failed.
fn create_temp(
    path: &Path,
    mut next_count: impl FnMut() -> u64,
) -> Result<(fs::File, PathBuf), ScipError> {
    let mut last = path.to_path_buf();
    for _ in 0..TEMP_ATTEMPTS {
        let temp = path.with_file_name(temp_name(next_count()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => return Ok((file, temp)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = temp,
            Err(source) => return Err(ScipError::Io { path: temp, source }),
        }
    }
    Err(ScipError::Io {
        path: last,
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free temporary file name",
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_the_file_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        fs::write(&out, b"old").unwrap();
        write_atomic(&out, b"new").unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"new");
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["index.scip"]);
    }

    fn dir_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A counter that gives each of `counts` once.
    fn counts(counts: &[u64]) -> impl FnMut() -> u64 + '_ {
        let mut counts = counts.iter();
        move || *counts.next().expect("a free temporary name")
    }

    #[test]
    fn atomic_write_keeps_a_precreated_temporary_name() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        fs::write(&out, b"old").unwrap();
        // The current naming, so that the write must skip this file.
        let taken = dir.path().join(temp_name(0));
        fs::write(&taken, b"sentinel").unwrap();
        write_atomic_with(&out, b"new", counts(&[0, 1])).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"new");
        assert_eq!(fs::read(&taken).unwrap(), b"sentinel");
        assert_eq!(
            dir_names(dir.path()),
            [temp_name(0), "index.scip".to_owned()]
        );
    }

    #[test]
    fn atomic_write_skips_a_taken_counter_name() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        // The counter gives the taken names first, so the collision happens on every run.
        let taken: Vec<_> = (7..10)
            .map(|n| {
                let p = dir.path().join(temp_name(n));
                fs::write(&p, b"sentinel").unwrap();
                p
            })
            .collect();
        let (_, temp) = create_temp(&out, counts(&[7, 8, 9, 10])).unwrap();
        assert_eq!(temp, dir.path().join(temp_name(10)));
        for p in taken {
            assert_eq!(fs::read(&p).unwrap(), b"sentinel");
        }
    }

    #[test]
    fn atomic_write_gives_up_when_every_name_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        fs::write(dir.path().join(temp_name(0)), b"sentinel").unwrap();
        let Err(ScipError::Io { path, source }) = write_atomic_with(&out, b"new", || 0) else {
            panic!("a write with no free name must fail");
        };
        assert_eq!(path, dir.path().join(temp_name(0)));
        assert_eq!(source.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!out.exists());
    }

    #[test]
    fn an_output_name_of_the_longest_length_is_written() {
        let dir = tempfile::tempdir().unwrap();
        // 255 bytes is the longest name that a file system takes. A temporary name that held it
        // would be longer, and the create would fail.
        for length in [235, 236, 245, 255] {
            let name = format!("{}.scip", "a".repeat(length - ".scip".len()));
            assert_eq!(name.len(), length);
            let out = dir.path().join(&name);
            write_atomic(&out, b"one").unwrap();
            write_atomic(&out, b"two").unwrap();
            assert_eq!(fs::read(&out).unwrap(), b"two");
        }
        assert_eq!(dir_names(dir.path()).len(), 4);
    }

    #[test]
    fn an_error_names_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // The folder does not exist, so the create of the temporary file fails.
        let missing = dir.path().join("none").join("index.scip");
        let Err(ScipError::Io { path, .. }) = write_atomic(&missing, b"x") else {
            panic!("a missing folder must fail");
        };
        assert_eq!(path.parent(), missing.parent());
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(".scippy-tmp-"), "{name}");
        // The rename fails: a folder holds the output name. The message names both paths.
        let out = dir.path().join("index.scip");
        fs::create_dir(&out).unwrap();
        let Err(error) = write_atomic(&out, b"x") else {
            panic!("a folder cannot be replaced by a file");
        };
        let text = error.to_string();
        assert!(text.contains(".scippy-tmp-"), "{text}");
        assert!(text.contains(&out.display().to_string()), "{text}");
    }

    #[test]
    fn the_folder_sync_reports_a_failure_and_accepts_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        sync_parent(&dir.path().join("index.scip")).unwrap();
        let Err(ScipError::Io { path, .. }) = sync_parent(&dir.path().join("none/index.scip"))
        else {
            panic!("a missing folder cannot be synced");
        };
        assert_eq!(path, dir.path().join("none"));
        // A bare file name means the current folder.
        sync_parent(Path::new("index.scip")).unwrap();
    }

    #[test]
    fn a_failed_rename_keeps_the_destination_and_removes_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory cannot be replaced by a file, so the rename fails.
        let out = dir.path().join("index.scip");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("keep"), b"old").unwrap();
        assert!(matches!(
            write_atomic(&out, b"new"),
            Err(ScipError::Io { .. })
        ));
        assert_eq!(fs::read(out.join("keep")).unwrap(), b"old");
        assert_eq!(dir_names(dir.path()), ["index.scip"]);
    }

    #[test]
    fn concurrent_writes_each_give_one_complete_payload() {
        let dir = tempfile::tempdir().unwrap();
        let handles: Vec<_> = (0..16u8)
            .map(|i| {
                let out = dir.path().join(format!("out-{}.scip", i % 4));
                std::thread::spawn(move || {
                    let payload = vec![i; 64 * 1024];
                    write_atomic(&out, &payload).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        for k in 0..4u8 {
            let got = fs::read(dir.path().join(format!("out-{k}.scip"))).unwrap();
            assert_eq!(got.len(), 64 * 1024);
            assert!(got.iter().all(|b| *b == got[0]));
            assert_eq!(got[0] % 4, k);
        }
        assert_eq!(dir_names(dir.path()).len(), 4);
    }

    #[test]
    fn a_failed_open_removes_no_file_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none").join("index.scip");
        assert!(write_atomic(&missing, b"x").is_err());
        assert!(dir_names(dir.path()).is_empty());
    }
}
