//! The symbol names of the headings of one note: `tests/fixtures/heading_names/n.md`.
//!
//! The fixture shows the approved difference D4. A name that contains `~` or starts with a
//! reserved prefix changes. Every other name stays as it was.

use std::path::Path;

use scippy_core::{IndexRequest, PreparedWorkspace, analyze};
use scippy_loci::LociPack;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/heading_names");

/// The symbol of each declaration of `n.md`, in document order, as (display name, name suffix).
fn names(root: &Path) -> Vec<(String, String)> {
    let out = tempfile::tempdir().unwrap();
    let request = IndexRequest::new(root, out.path().join("index.scip"));
    let snapshot = PreparedWorkspace::new(&request, &[&LociPack])
        .and_then(|workspace| analyze(&workspace, None))
        .unwrap();
    let paths: Vec<_> = snapshot
        .documents()
        .iter()
        .map(|d| d.path.clone())
        .collect();
    let doc = snapshot
        .documents()
        .iter()
        .find(|d| d.path == "n.md")
        .unwrap_or_else(|| panic!("{paths:?}"));
    doc.symbols
        .iter()
        .map(|s| {
            let suffix = s.symbol.split_once("`n.md`/").map_or("", |(_, rest)| rest);
            (s.display_name.clone(), suffix.to_string())
        })
        .collect()
}

/// The names before step E, sorted. Two pairs collide: `A~2` and `^x`.
const OLD: &[&str] = &[
    "", "A.", "`A~2`.", "`A~2`.", "`A~~2`.", "`^x~2`.", "`^x`.", "`^x`.", "`fn:y`.", "`x/y`.",
    "`a#b`.", "`~2`.", "`~`.", "`Éa`.",
];

#[test]
fn heading_names_are_distinct_and_the_plain_ones_are_unchanged() {
    let mut found = names(Path::new(FIXTURE));
    found.sort();
    let symbols: Vec<&str> = found.iter().map(|(_, s)| s.as_str()).collect();
    let mut unique = symbols.clone();
    unique.dedup();
    assert_eq!(
        unique.len(),
        symbols.len(),
        "a symbol repeats: {symbols:#?}"
    );
    assert_ne!(symbols.len(), 0);
    let mut old = OLD.to_vec();
    old.dedup();
    assert!(old.len() < OLD.len(), "the old names collide");
    let display: Vec<&str> = found.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(
        display,
        [
            "A", "A~2", "A~~2", "A~~~~2", "^x", "^x~2", "a#b", "n.md", "x/y", "~^x", "~fn:y", "~~",
            "~~2", "Éa",
        ]
    );
}
