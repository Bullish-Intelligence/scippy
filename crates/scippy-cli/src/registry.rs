//! The static registry of built-in language packs.

use clap::ValueEnum;
use scippy_core::LanguagePack;
use scippy_loci::LociPack;
use scippy_python::{PythonPack, PythonScippyPack};
use scippy_typescript::TypeScriptPack;

/// The engine that indexes Python.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum PythonEngine {
    /// Tree-sitter, Stack Graphs rules, and a graph search.
    #[default]
    StackGraphs,
    /// The Scippy engine and the pack in `languages/python/pack`.
    Scippy,
}

/// The built-in packs. Indexing and discovery both use this list.
pub fn registry(python: PythonEngine) -> [&'static dyn LanguagePack; 3] {
    let python: &'static dyn LanguagePack = match python {
        PythonEngine::StackGraphs => &PythonPack,
        PythonEngine::Scippy => &PythonScippyPack,
    };
    [python, &TypeScriptPack, &LociPack]
}
