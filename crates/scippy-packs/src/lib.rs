//! The built-in language packs that are data: the folders in `packs/`.
//!
//! A new language needs a folder there, its name in `build.rs`, its grammar in [`grammars`], and a
//! function here. It needs no other code.

use std::sync::LazyLock;

use scippy_core::DataPack;
use scippy_engine::{Grammar, Grammars, Pack, PackSource};

mod python_syntax;

mod embedded {
    use super::PackSource;

    include!(concat!(env!("OUT_DIR"), "/packs.rs"));
}

/// The grammars that are compiled in, by the name that `pack.toml` uses.
pub fn grammars() -> Grammars {
    Grammars::new()
        .with("go", Grammar::new(tree_sitter_go::LANGUAGE))
        .with(
            "python",
            Grammar::new(tree_sitter_python::LANGUAGE).with_repair(python_syntax::repair),
        )
        .with("rust", Grammar::new(tree_sitter_rust::LANGUAGE))
        .with("gomod", Grammar::new(tree_sitter_gomod_orchard::LANGUAGE))
}

/// The tests load each embedded pack, so a pack that does not load never reaches a user.
fn load(source: &PackSource) -> DataPack {
    match Pack::load(source, &grammars()) {
        Ok(pack) => DataPack::new(pack),
        Err(error) => panic!("an embedded pack does not load: {error}"),
    }
}

pub fn go() -> &'static DataPack {
    static PACK: LazyLock<DataPack> = LazyLock::new(|| load(&embedded::go()));
    &PACK
}

pub fn python() -> &'static DataPack {
    static PACK: LazyLock<DataPack> = LazyLock::new(|| load(&embedded::python()));
    &PACK
}

pub fn rust() -> &'static DataPack {
    static PACK: LazyLock<DataPack> = LazyLock::new(|| load(&embedded::rust()));
    &PACK
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// The embedded text is the text of the folder, so no file of a pack can be missed.
    #[test]
    fn each_embedded_pack_is_its_folder_and_loads() {
        for (id, embedded) in [
            ("go", embedded::go()),
            ("python", embedded::python()),
            ("rust", embedded::rust()),
        ] {
            let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../packs")
                .join(id);
            let folder = PackSource::read_dir(&folder).expect("the pack folder reads");
            assert_eq!(embedded, folder, "{id}");
            load(&embedded);
        }
    }

    /// The symbols name the version of typeshed that the built-in classes come from.
    #[test]
    fn the_version_of_the_python_library_is_the_commit_of_its_source() {
        let source = embedded::python();
        let classes = source.builtin_classes.expect("Python has built-in classes");
        let (_, rest) = classes
            .split_once("commit ")
            .expect("a commit in the header");
        let version = format!("version = \"typeshed-{}\"", &rest[..12]);
        assert!(source.table.contains(&version), "{version}");
    }
}
