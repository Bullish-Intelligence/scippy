//! The static registry of built-in language packs.

use scippy_core::LanguagePack;
use scippy_notes::NotesPack;
use scippy_python::PythonScippyPack;
use scippy_rust::RustPack;

/// The built-in packs. Indexing and discovery both use this list.
pub fn registry() -> [&'static dyn LanguagePack; 3] {
    [
        &PythonScippyPack,
        &NotesPack {
            // The meaning of the `metalayer` commands stays as it is.
            section_digests: false,
        },
        &RustPack,
    ]
}
