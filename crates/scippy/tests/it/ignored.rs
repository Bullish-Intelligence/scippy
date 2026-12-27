//! What the ignore files of a project hide: notes, and no code.
//! The projects are no git repositories: the files are read by their names.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use scippy::Scippy;
use scippy_model::{Outcome, Snapshot};

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Index a new project that holds `files`.
fn index(files: &[(&str, &str)]) -> Snapshot {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        write(dir.path(), path, text);
    }
    let indexed = Scippy::open(dir.path()).index().expect("the project");
    indexed.snapshot().clone()
}

fn indexed_paths(files: &[(&str, &str)]) -> Vec<String> {
    index(files)
        .files
        .iter()
        .map(|f| f.path.as_str().to_owned())
        .collect()
}

#[test]
fn a_root_ignore_file_hides_a_note_and_no_code() {
    let paths = indexed_paths(&[
        (".gitignore", "Secret.md\nsecret.py\n"),
        ("Home.md", "# Home\n"),
        ("Secret.md", "# Secret\n"),
        ("secret.py", "def secret():\n    pass\n"),
    ]);
    assert_eq!(paths, ["Home.md", "secret.py"]);
}

#[test]
fn an_ignored_folder_hides_its_notes_and_no_code() {
    let paths = indexed_paths(&[
        (".gitignore", "private/\n"),
        ("Home.md", "# Home\n"),
        ("private/Plan.md", "# Plan\n"),
        ("private/deep/More.md", "# More\n"),
        ("private/tool.py", "def tool():\n    pass\n"),
    ]);
    assert_eq!(paths, ["Home.md", "private/tool.py"]);
}

/// Say which of the notes the patterns leave in the index.
fn kept(patterns: &str, notes: &[&str]) -> Vec<String> {
    let mut files = vec![(".gitignore", patterns)];
    files.extend(notes.iter().map(|path| (*path, "# Note\n")));
    indexed_paths(&files)
}

#[test]
fn a_star_stands_for_a_part_of_a_name() {
    let notes = ["a.draft.md", "sub/b.draft.md", "draft.md"];
    assert_eq!(kept("*.draft.md\n", &notes), ["draft.md"]);
    let notes = ["out/a.md", "out/deep/b.md", "sub/out/c.md"];
    assert_eq!(
        kept("out/*.md\n", &notes),
        ["out/deep/b.md", "sub/out/c.md"]
    );
}

#[test]
fn a_folder_pattern_counts_at_any_depth_and_names_no_file() {
    let notes = [
        "drafts/a.md",
        "sub/drafts/deep/b.md",
        "other/drafts",
        "sub/drafts.md",
    ];
    assert_eq!(kept("drafts/\n", &notes), ["sub/drafts.md"]);
    let notes = ["drafts", "notes/drafts.md"];
    assert_eq!(kept("drafts.md/\n", &notes), ["notes/drafts.md"]);
}

#[test]
fn a_slash_at_the_start_or_in_the_middle_ties_a_pattern_to_the_root() {
    let notes = ["top.md", "sub/top.md"];
    assert_eq!(kept("/top.md\n", &notes), ["sub/top.md"]);
    let notes = ["x/a.md", "p/q/x/b.md", "x/deep/c.md", "y.md"];
    assert_eq!(kept("**/x/*.md\n", &notes), ["x/deep/c.md", "y.md"]);
}

#[test]
fn a_negated_pattern_takes_a_file_back_but_not_out_of_a_hidden_folder() {
    let notes = ["keep-not.md", "keep.md", "sub/keep.md"];
    assert_eq!(
        kept("keep*\n!keep.md\n", &notes),
        ["keep.md", "sub/keep.md"]
    );
    let notes = ["gone/keep.md", "part/keep.md", "part/other.md"];
    let patterns = "gone/\n!gone/keep.md\npart/*\n!part/keep.md\n";
    assert_eq!(kept(patterns, &notes), ["part/keep.md"]);
}

#[test]
fn spaces_comments_line_ends_and_case_are_read_as_git_reads_them() {
    let notes = ["a.md", "b.md", "c.md", "#d.md", "E.md"];
    let patterns = "\u{feff}a.md  \r\n# b.md\r\n\r\nc.md\r\n\\#d.md\r\ne.md\r\n";
    assert_eq!(kept(patterns, &notes), ["E.md", "b.md"]);
}

#[test]
fn a_later_ignore_file_wins() {
    let paths = indexed_paths(&[
        (".gitignore", "a.md\nb.md\n"),
        (".ignore", "!a.md\n!b.md\n"),
        (".lociignore", "b.md\n"),
        ("a.md", "# A\n"),
        ("b.md", "# B\n"),
    ]);
    assert_eq!(paths, ["a.md"]);
}

#[test]
fn braces_are_plain_characters() {
    let notes = ["a.md", "a{b.md", "b.md", "{a,b}.md"];
    assert_eq!(kept("a{b.md\n{a,b}.md\n", &notes), ["a.md", "b.md"]);
    let notes = ["{a.md", "{}.md", "x.md"];
    assert_eq!(kept("\\{a.md\n[{}]}.md\n", &notes), ["x.md"]);
}

/// Git accepts such a line and matches nothing with it. The run goes on, and so do the other
/// lines.
#[test]
fn a_pattern_that_is_not_valid_hides_nothing() {
    let notes = ["[.md", "[abc", "gone.md", "n.md"];
    let patterns = "[abc\n[\nn.md\\\ngone.md\n";
    let mut files = vec![(".gitignore", patterns)];
    files.extend(notes.iter().map(|path| (*path, "# Note\n")));
    // `[abc` has no extension of a note, so no pack takes it.
    assert_eq!(indexed_paths(&files), ["[.md", "n.md"]);
}

#[test]
fn a_line_that_is_not_utf8_leaves_the_other_lines() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".gitignore"), b"caf\xe9.md\ngone.md\n").unwrap();
    write(dir.path(), "cafe.md", "# Cafe\n");
    write(dir.path(), "gone.md", "# Gone\n");
    let indexed = Scippy::open(dir.path()).index().expect("the project");
    let paths: Vec<&str> = indexed
        .snapshot()
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(paths, ["cafe.md"]);
}

/// A note that the author wants to keep out must not get in because a rule was lost.
#[test]
fn an_ignore_file_that_cannot_be_read_fails_the_run() {
    let dir = tempfile::tempdir().unwrap();
    // A folder at the name of the file cannot be read, also by an administrator.
    fs::create_dir(dir.path().join(".gitignore")).unwrap();
    let Err(error) = Scippy::open(dir.path()).index() else {
        panic!("the run must fail");
    };
    let message = error.to_string();
    assert!(
        message.contains("cannot read ") && message.contains("/.gitignore"),
        "{message}"
    );
}

/// The patterns of a folder count from it, and the deepest file with a pattern decides.
#[test]
fn an_ignore_file_in_a_folder_hides_what_is_below_it() {
    let paths = indexed_paths(&[
        (".gitignore", "draft*.md\nout/\n"),
        ("Inner.md", "# Inner\n"),
        ("draft.md", "# Draft\n"),
        (
            "sub/.gitignore",
            "/Inner.md\n!draft-2.md\ndeep/*.md\n!out/\n",
        ),
        ("sub/.ignore", "gone/\n"),
        ("sub/Inner.md", "# Inner\n"),
        ("sub/draft.md", "# Draft\n"),
        ("sub/draft-2.md", "# Draft\n"),
        ("sub/deep/a.md", "# A\n"),
        ("sub/deep/.gitignore", "!b.md\n"),
        ("sub/deep/b.md", "# B\n"),
        ("sub/deep/Inner.md/c.md", "# C\n"),
        ("sub/gone/.gitignore", "!d.md\n"),
        ("sub/gone/d.md", "# D\n"),
        ("sub/out/e.md", "# E\n"),
        ("out/f.md", "# F\n"),
        ("sub/tool.py", "x = 1\n"),
    ]);
    assert_eq!(
        paths,
        [
            "Inner.md",
            "sub/deep/b.md",
            "sub/draft-2.md",
            "sub/out/e.md",
            "sub/tool.py"
        ]
    );
}

#[test]
fn an_ignore_file_in_a_folder_that_cannot_be_read_fails_the_run() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("sub/.gitignore")).unwrap();
    write(dir.path(), "sub/a.md", "# A\n");
    let Err(error) = Scippy::open(dir.path()).index() else {
        panic!("the run must fail");
    };
    let message = error.to_string();
    assert!(message.contains("sub/.gitignore"), "{message}");
}

#[test]
fn a_link_to_an_ignored_note_is_unindexed() {
    let home = "[[Secret.md]]\n[a](Secret.md)\n[b](private/Plan.md)\n";
    let facts = index(&[
        (".gitignore", "Secret.md\nprivate/\n"),
        ("Home.md", home),
        ("Secret.md", "# Secret\n"),
        ("private/Plan.md", "# Plan\n"),
    ]);
    let note = facts
        .files
        .iter()
        .find(|f| f.path.as_str() == "Home.md")
        .expect("the note");
    let reasons: BTreeMap<&str, Option<&str>> = note
        .references
        .iter()
        .map(|r| {
            let text = &home[r.span.start as usize..r.span.end as usize];
            let reason = match &r.outcome {
                Outcome::Unresolved { reason } => Some(reason.as_str()),
                _ => None,
            };
            (text, reason)
        })
        .collect();
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    assert!(
        reasons.values().all(|r| *r == Some("not-indexed")),
        "{reasons:?}"
    );
}
