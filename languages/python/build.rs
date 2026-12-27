//! Embed the whole Python pack folder (`pack.toml` and every query file) in the library.
//!
//! Reading the folder here keeps the list of query files in one place: the files themselves and
//! `pack.toml`.

use std::path::{Path, PathBuf};

fn pack_embed(manifest: &Path, out: &Path) {
    let pack_dir = manifest.join("../../packs/python");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&pack_dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", pack_dir.display()))
        .map(|entry| entry.expect("pack entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "scm"))
        .collect();
    files.sort();
    let mut source = String::from(
        "pub fn pack_source() -> ::scippy_engine::PackSource {\n    ::scippy_engine::PackSource {\n        table: include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../packs/python/pack.toml\")).to_owned(),\n        queries: vec![\n",
    );
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy();
        let rel = file
            .strip_prefix(&pack_dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        source.push_str(&format!(
            "            ({name:?}.to_owned(), include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../packs/python/{rel}\")).to_owned()),\n",
        ));
        println!("cargo:rerun-if-changed={rel}");
    }
    source.push_str(
        "        ],\n        builtin_classes: Some(include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../packs/python/data/builtins.py\")).to_owned()),\n    }\n}\n",
    );
    let target = out.join("pack_embedded.rs");
    std::fs::write(&target, source)
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", target.display()));
    println!("cargo:rerun-if-changed=../../packs/python");
    println!("cargo:rerun-if-changed=../../packs/python/pack.toml");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for rel in [
        "../../packs/python/data/builtins.py",
        "../../packs/python/data/stubs/typing.py",
        "../../packs/python/data/stubs/collections/abc.py",
    ] {
        println!("cargo:rerun-if-changed={rel}");
    }
    let manifest =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    pack_embed(&manifest, &out);
}
