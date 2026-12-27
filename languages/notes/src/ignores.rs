//! The ignore files of the project root, read as git reads them. The matcher comes from ripgrep,
//! and its syntax differs a little from git, so each line is rewritten first.

use std::io::ErrorKind;
use std::path::Path;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use scippy_core::PrepareError;

/// The files of the project root whose patterns hide notes. A later line wins over an earlier
/// one, so the order matters.
const IGNORE_FILES: [&str; 3] = [".gitignore", ".ignore", ".lociignore"];

/// Read the ignore files into one matcher. A file that exists and cannot be read fails the run:
/// without it, a note that its author wants to keep out would get into the index.
pub(crate) fn read(root: &Path) -> Result<Gitignore, PrepareError> {
    let fail = |message: String| PrepareError {
        pack: "notes".into(),
        message,
    };
    // The paths of a walk are relative to the root already. With the root `.`, the matcher takes
    // them as they are.
    let mut builder = GitignoreBuilder::new(".");
    // To git, a `[` with no end is not a plain character.
    builder.allow_unclosed_class(false);
    for name in IGNORE_FILES {
        let bytes = match std::fs::read(root.join(name)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(fail(format!("cannot read {name}: {error}"))),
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
