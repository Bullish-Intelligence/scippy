//! The ignore files of a project, read as git reads them. The matcher comes from ripgrep, and its
//! syntax differs a little from git, so each line is rewritten first.
//!
//! The files of the deepest folder decide first, then those of the folders above it up to the
//! project root, then `.git/info/exclude`, and last the ignore file that git has for every project
//! of the user. The first of them with a pattern for the path decides. Nothing reads the ignore
//! files of the folders above the project root.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder, gitconfig_excludes_path};
use scippy_core::PrepareError;

/// The files of a folder whose patterns hide notes in it. A later line wins over an earlier one,
/// so the order matters.
const IGNORE_FILES: [&str; 3] = [".gitignore", ".ignore", ".lociignore"];

/// The patterns that hide notes.
pub(crate) struct Ignores {
    root: PathBuf,
    /// The patterns that stand outside the folders of the project, the stronger ones first.
    outside: Vec<Gitignore>,
    /// The patterns of each folder, by its path below the root. A folder comes in when the walk
    /// asks for the first path in it, so nothing reads a folder that the walk does not enter.
    folders: Mutex<HashMap<String, Arc<Gitignore>>>,
}

impl Ignores {
    pub fn new(root: &Path) -> Result<Self, PrepareError> {
        Self::with_global(root, gitconfig_excludes_path())
    }

    /// `global` is the ignore file for every project of the user.
    fn with_global(root: &Path, global: Option<PathBuf>) -> Result<Self, PrepareError> {
        let own = root.join(".git/info/exclude");
        let outside = [Some(own), global].into_iter().flatten();
        let ignores = Self {
            root: root.to_path_buf(),
            outside: outside.map(|f| read(&[f])).collect::<Result<_, _>>()?,
            folders: Mutex::default(),
        };
        // A file of the root that cannot be read fails the run before the walk.
        ignores.folder("")?;
        Ok(ignores)
    }

    /// Say whether the patterns hide a path below the root. The walk asks for each folder before
    /// its content, so this looks at no parent of the path.
    pub fn hide(&self, path: &str, is_dir: bool) -> Result<bool, PrepareError> {
        let mut folder = path;
        while !folder.is_empty() {
            folder = folder.rsplit_once('/').map_or("", |(above, _)| above);
            let below = path[folder.len()..].trim_start_matches('/');
            if let Some(hidden) = decision(&*self.folder(folder)?, below, is_dir) {
                return Ok(hidden);
            }
        }
        let mut outside = self.outside.iter();
        Ok(outside
            .find_map(|patterns| decision(patterns, path, is_dir))
            .unwrap_or(false))
    }

    fn folder(&self, path: &str) -> Result<Arc<Gitignore>, PrepareError> {
        let mut folders = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(patterns) = folders.get(path) {
            return Ok(Arc::clone(patterns));
        }
        let files = IGNORE_FILES.map(|name| self.root.join(path).join(name));
        let patterns = Arc::new(read(&files)?);
        folders.insert(path.to_owned(), Arc::clone(&patterns));
        Ok(patterns)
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

/// Read ignore files into one matcher. A file that exists and cannot be read fails the run:
/// without it, a note that its author wants to keep out would get into the index.
fn read(files: &[PathBuf]) -> Result<Gitignore, PrepareError> {
    let fail = |message: String| PrepareError {
        pack: "notes".into(),
        message,
    };
    // Each path is asked for relative to the folder of its patterns. With the root `.`, the
    // matcher takes it as it is.
    let mut builder = GitignoreBuilder::new(".");
    // To git, a `[` with no end is not a plain character.
    builder.allow_unclosed_class(false);
    for file in files {
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            // The `.git` of a worktree is a file, with no `info` below it.
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                continue;
            }
            Err(e) => return Err(fail(format!("cannot read {}: {e}", file.display()))),
        };
        // A line that is not UTF-8 matches no path of the index, with or without the loss.
        let text = String::from_utf8_lossy(&bytes);
        for line in text.strip_prefix('\u{feff}').unwrap_or(&text).lines() {
            // The only error is a pattern that is not valid. Git matches nothing with such a
            // line, so to drop it hides what git hides. A failed run would leave a project that
            // git accepts with no index at all.
            let _ = builder.add_line(None, &as_git(line));
        }
    }
    builder.build().map_err(|error| fail(error.to_string()))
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
        let ignores = Ignores::with_global(root, Some(global)).unwrap();
        let hidden = |path| ignores.hide(path, false).unwrap();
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
            let ignores = Ignores::with_global(dir.path(), global).unwrap();
            assert!(!ignores.hide("a/b.md", false).unwrap());
        }
    }
}
