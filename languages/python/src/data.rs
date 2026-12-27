//! The Python pack's own copy of the builtins data. The file lives under `packs/python/data/` and
//! is embedded with the pack.

/// The builtins source, including the typeshed version in its header.
pub const BUILTINS_SOURCE: &str = include_str!("../../../packs/python/data/builtins.py");
