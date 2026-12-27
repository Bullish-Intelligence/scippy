//! The ignore files of a project, read as git reads them. The matcher comes from ripgrep, and its
//! syntax differs a little from git, so each line is rewritten first.
//!
//! The files of the deepest folder decide first, then those of the folders above it up to the
//! project root, then `.git/info/exclude`, and last the ignore file that git has for every project
//! of the user. The first of them with a pattern for the path decides. Nothing reads the ignore
//! files of the folders above the project root.
//!
//! The run records the files that it reads, so an edit of one makes the index stale.

use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder, gitconfig_excludes_path};
use scippy_model::{AnalysisInput, sha256_hex};

use crate::error::ScippyError;

/// The files of a folder whose patterns hide files in it. A later line wins over an earlier one,
/// so the order matters.
const IGNORE_FILES: [&str; 3] = [".gitignore", ".ignore", ".lociignore"];

/// The ignore file of git that only this copy of the project has.
const OWN_EXCLUDE: &str = ".git/info/exclude";

/// The patterns of the ignore files of a project.
pub(crate) struct Ignores {
    root: PathBuf,
    /// The patterns that stand outside the folders of the project, the stronger ones first.
    outside: Vec<Gitignore>,
    /// The patterns of each folder, by its path below the root. A folder comes in when the walk
    /// asks for the first path in it, so nothing reads a folder that the walk does not enter.
    folders: HashMap<String, Gitignore>,
    /// The hash of the bytes of each file that was read, by its path below the root, or the full
    /// path of the file of the user. `None`: no regular file is there, and the appearance of one
    /// counts. Only the places at the root are kept without a hash. A path that is not UTF-8 is
    /// read and obeyed, and it is not kept.
    seen: BTreeMap<String, Option<String>>,
}

impl Ignores {
    pub fn new(root: &Path) -> Result<Self, ScippyError> {
        Self::with_global(root, gitconfig_excludes_path())
    }

    /// `global` is the ignore file for every project of the user.
    fn with_global(root: &Path, global: Option<PathBuf>) -> Result<Self, ScippyError> {
        let mut ignores = Self {
            root: root.to_path_buf(),
            outside: Vec::new(),
            folders: HashMap::new(),
            seen: BTreeMap::new(),
        };
        // A relative path counts from the working folder, not from the root.
        let global = global.map(|file| std::path::absolute(&file).unwrap_or(file));
        for file in [Some(PathBuf::from(OWN_EXCLUDE)), global]
            .into_iter()
            .flatten()
        {
            let patterns = ignores.read(&[file], true)?;
            ignores.outside.push(patterns);
        }
        // A file of the root that cannot be read fails the run before the walk.
        ignores.folder("")?;
        Ok(ignores)
    }

    /// Say whether the patterns hide a path below the root. The walk asks for each folder before
    /// its content, so this looks at no parent of the path.
    pub fn hide(&mut self, path: &str, is_dir: bool) -> Result<bool, ScippyError> {
        let mut folder = path;
        while !folder.is_empty() {
            folder = folder.rsplit_once('/').map_or("", |(above, _)| above);
            let below = path[folder.len()..].trim_start_matches('/');
            if let Some(hidden) = decision(self.folder(folder)?, below, is_dir) {
                return Ok(hidden);
            }
        }
        let mut outside = self.outside.iter();
        Ok(outside
            .find_map(|patterns| decision(patterns, path, is_dir))
            .unwrap_or(false))
    }

    /// The files that were read, and the absent places at the root, sorted by path.
    pub fn inputs(self) -> Vec<AnalysisInput> {
        let seen = self.seen.into_iter();
        seen.map(|(path, sha256)| AnalysisInput { path, sha256 })
            .collect()
    }

    fn folder(&mut self, path: &str) -> Result<&Gitignore, ScippyError> {
        if !self.folders.contains_key(path) {
            let files = IGNORE_FILES.map(|name| Path::new(path).join(name));
            let patterns = self.read(&files, path.is_empty())?;
            self.folders.insert(path.to_owned(), patterns);
        }
        Ok(&self.folders[path])
    }

    /// Keep what was found at the path of a file. See `seen`.
    fn record(&mut self, file: &Path, sha256: Option<String>, keep_absent: bool) {
        if let Some(path) = file.to_str()
            && (sha256.is_some() || keep_absent)
        {
            self.seen.insert(path.to_owned(), sha256);
        }
    }

    /// Read ignore files into one matcher. A file that exists and cannot be read fails the run:
    /// without it, a file that its author wants to keep out would get into the index.
    fn read(&mut self, files: &[PathBuf], keep_absent: bool) -> Result<Gitignore, ScippyError> {
        // Each path is asked for relative to the folder of its patterns. With the root `.`, the
        // matcher takes it as it is.
        let mut builder = GitignoreBuilder::new(".");
        // To git, a `[` with no end is not a plain character.
        builder.allow_unclosed_class(false);
        for file in files {
            let disk = self.root.join(file);
            // `check` compares regular files only, so anything else is absent in the record,
            // such as the null device.
            let regular = disk.is_file();
            let bytes = match std::fs::read(&disk) {
                Ok(bytes) => bytes,
                // The `.git` of a worktree is a file, with no `info` below it.
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                    self.record(file, None, keep_absent);
                    continue;
                }
                Err(e) => {
                    let message = format!("cannot read {}: {e}", disk.display());
                    return Err(ScippyError::Config(message));
                }
            };
            self.record(file, regular.then(|| sha256_hex(&bytes)), keep_absent);
            // A line that is not UTF-8 matches no path of the index, with or without the loss.
            let text = String::from_utf8_lossy(&bytes);
            for line in text.strip_prefix('\u{feff}').unwrap_or(&text).lines() {
                // The only error is a pattern that is not valid. Git matches nothing with such a
                // line, so to drop it hides what git hides. A failed run would leave a project
                // that git accepts with no index at all.
                let _ = builder.add_line(None, &as_git(line));
            }
        }
        builder
            .build()
            .map_err(|error| ScippyError::Config(error.to_string()))
    }
}

/// What the patterns say about a path. `None`: no pattern names it.
fn decision(patterns: &Gitignore, path: &str, is_dir: bool) -> Option<bool> {
    match patterns.matched(path, is_dir) {
        Match::None => None,
        Match::Ignore(_) => Some(true),
        Match::Whitelist(_) => Some(false),
    }
}

/// Rewrite a line so that the matcher reads it as git does: `{` and `}` are plain characters to
/// git, and alternatives to the matcher. A class stays as it is written.
fn as_git(line: &str) -> String {
    let mut pattern = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                pattern.push(c);
                pattern.extend(chars.next());
            }
            '{' | '}' => pattern.extend(['\\', c]),
            '[' => {
                let (class, rest) = chars.as_str().split_at(class_len(chars.as_str()));
                pattern.push(c);
                pattern.push_str(class);
                chars = rest.chars();
            }
            _ => pattern.push(c),
        }
    }
    pattern
}

/// The length of the class that starts `text`, after its `[` and with its `]`. A `]` that comes
/// first is one of its characters.
fn class_len(text: &str) -> usize {
    let first = usize::from(text.starts_with(['!', '^']));
    text.char_indices()
        .skip(first + 1)
        .find(|(_, c)| *c == ']')
        .map_or(text.len(), |(at, _)| at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, file: &str, text: &str) {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn the_files_of_git_outside_the_folders_decide_last() {
        let dir = tempfile::tempdir().unwrap();
        let root = &dir.path().join("project");
        let global = dir.path().join("global");
        write(dir.path(), "global", "*.tmp.md\nkept.md\n/top.md\nown.md\n");
        write(root, ".git/info/exclude", "!own.md\nlocal.md\n");
        write(root, "a/.gitignore", "!kept.md\n");
        let mut ignores = Ignores::with_global(root, Some(global)).unwrap();
        let mut hidden = |path| ignores.hide(path, false).unwrap();
        for path in [
            "x.tmp.md",
            "a/b/x.tmp.md",
            "kept.md",
            "top.md",
            "a/local.md",
        ] {
            assert!(hidden(path), "{path}");
        }
        for path in ["a/kept.md", "a/b/kept.md", "a/top.md", "own.md", "b.md"] {
            assert!(!hidden(path), "{path}");
        }
    }

    #[test]
    fn a_project_without_the_files_of_git_hides_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // The `.git` of a worktree.
        write(dir.path(), ".git", "gitdir: ../main/.git/worktrees/x\n");
        let global = dir.path().join("gone");
        for global in [None, Some(global)] {
            let mut ignores = Ignores::with_global(dir.path(), global).unwrap();
            assert!(!ignores.hide("a/b.md", false).unwrap());
        }
    }

    /// A place at the root is recorded also when it is absent. A folder below it is recorded only
    /// for the files that it has.
    #[test]
    fn records_what_it_read_and_the_absent_places_at_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = &dir.path().join("project");
        let global = dir.path().join("global");
        write(root, ".gitignore", "a.md\n");
        write(root, "sub/.ignore", "b.md\n");
        std::fs::create_dir_all(root.join("other")).unwrap();
        let mut ignores = Ignores::with_global(root, Some(global.clone())).unwrap();
        ignores.hide("sub/x.md", false).unwrap();
        ignores.hide("other/x.md", false).unwrap();
        let inputs: Vec<(String, bool)> = ignores
            .inputs()
            .into_iter()
            .map(|i| (i.path, i.sha256.is_some()))
            .collect();
        let row = |path: &str, read| (path.to_owned(), read);
        assert_eq!(
            inputs,
            [
                row(".git/info/exclude", false),
                row(".gitignore", true),
                row(".ignore", false),
                row(".lociignore", false),
                row(global.to_str().unwrap(), false),
                row("sub/.ignore", true),
            ]
        );
    }

    /// A path of the machine that is no text is read all the same, and no record holds it.
    #[cfg(unix)]
    #[test]
    fn a_global_file_at_a_path_that_is_not_utf8_counts() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let root = &dir.path().join("project");
        let home = dir.path().join(std::ffi::OsStr::from_bytes(b"home\xff"));
        write(&home, "ignore", "private.md\n");
        std::fs::create_dir_all(root).unwrap();
        let mut ignores = Ignores::with_global(root, Some(home.join("ignore"))).unwrap();
        assert!(ignores.hide("private.md", false).unwrap());
        let inputs = ignores.inputs();
        assert!(
            inputs.iter().all(|i| !i.path.starts_with('/')),
            "{inputs:?}"
        );
    }
}
