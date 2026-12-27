//! Embed the pack folders in the library, so that a binary needs no file beside it.
//!
//! The list of the packs is `PACKS`. A folder is one unit: `pack.toml`, every query file, and the
//! source file of the built-in classes, if `pack.toml` names one.

use std::fmt::Write;
use std::path::{Path, PathBuf};

const PACKS: [&str; 3] = ["go", "python", "rust"];

fn main() {
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs");
    println!("cargo:rerun-if-changed=build.rs");
    let mut code = String::new();
    for id in PACKS {
        let folder = packs.join(id);
        println!("cargo:rerun-if-changed={}", folder.display());
        embed(&mut code, id, &folder);
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out.join("packs.rs"), code).expect("the build folder is writable");
}

/// Write the function `id()` that gives the text of the folder.
fn embed(code: &mut String, id: &str, folder: &Path) {
    let text = |file: &str| {
        let path = folder.join(file).canonicalize();
        let path = path.unwrap_or_else(|e| panic!("packs/{id}/{file}: {e}"));
        format!("include_str!({path:?}).to_owned()")
    };
    let table = std::fs::read_to_string(folder.join("pack.toml")).expect("a pack has a table");
    let mut queries: Vec<String> = std::fs::read_dir(folder)
        .expect("a pack is a folder")
        .map(|entry| entry.expect("the folder reads").file_name())
        .filter_map(|name| name.into_string().ok())
        .filter(|name| name.ends_with(".scm"))
        .collect();
    queries.sort();
    let queries: Vec<String> = queries
        .iter()
        .map(|q| format!("({q:?}.to_owned(), {})", text(q)))
        .collect();
    let classes = table
        .lines()
        .find_map(|line| line.strip_prefix("class_file = \"")?.strip_suffix('"'));
    let classes = classes.map_or("None".to_owned(), |file| format!("Some({})", text(file)));
    writeln!(
        code,
        "pub fn {id}() -> PackSource {{ PackSource {{ table: {}, queries: vec![{}], \
         builtin_classes: {classes} }} }}",
        text("pack.toml"),
        queries.join(", "),
    )
    .expect("a string takes every text");
}
