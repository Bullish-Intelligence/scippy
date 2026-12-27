use std::path::{Path, PathBuf};

fn main() {
    let root =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../packs/rust");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let table = std::fs::read_to_string(root.join("pack.toml")).unwrap();
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "scm") {
            names.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    names.sort();
    let mut text = String::from(
        "pub fn pack_source() -> ::scippy_engine::PackSource {\n    ::scippy_engine::PackSource {\n        table: ",
    );
    text.push_str(&format!(
        "{:?}.to_owned(),\n        queries: vec![\n",
        table
    ));
    for name in names {
        let rel = Path::new(&name);
        text.push_str(&format!(
            "            ({name:?}.to_owned(), include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../packs/rust/{}\")).to_owned()),\n",
            rel.display()
        ));
        println!("cargo:rerun-if-changed=../../packs/rust/{name}");
    }
    text.push_str("        ],\n        builtin_classes: None,\n    }\n}\n");
    std::fs::write(out.join("pack_embedded.rs"), text).unwrap();
    println!("cargo:rerun-if-changed=../../packs/rust");
}
