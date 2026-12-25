//! A minimal Rust pack on the Scippy engine.

use scippy_engine::{Grammar, Grammars, PackSource};

/// The files of the pack, embedded.
pub fn pack_source() -> PackSource {
    PackSource {
        table: include_str!("../pack/pack.toml").to_owned(),
        queries: [
            ("declarations.scm", include_str!("../pack/declarations.scm")),
            ("scopes.scm", include_str!("../pack/scopes.scm")),
        ]
        .map(|(name, text)| (name.to_owned(), text.to_owned()))
        .into(),
    }
}

pub fn grammars() -> Grammars {
    Grammars::new().with("rust", Grammar::new(tree_sitter_rust::LANGUAGE))
}

pub mod scippy;
pub use scippy::RustPack;
