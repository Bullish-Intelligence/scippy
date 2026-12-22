//! The Python pack's own copies of the builtins and standard-library stub data.
//!
//! The data files live under `pack/data/` and are embedded with the pack.

/// The root path of the stub modules. The binding rules remove it from the file name of a stub
/// to get the module name.
pub const STUB_ROOT_PATH: &str = "<stubs>/";

/// The builtins source, including the typeshed version in its header.
pub const BUILTINS_SOURCE: &str = include_str!("../../../packs/python/data/builtins.py");

/// A standard-library stub module that the pack ships.
#[derive(Clone, Copy, Debug)]
pub struct StubModule {
    /// The module name, as `import` writes it. Dots are package separators.
    pub module: &'static str,
    /// The source of the stub module.
    pub source: &'static str,
}

impl StubModule {
    /// The name of the asset in the resolver: `<stubs>/typing.py`.
    pub fn file_name(&self) -> String {
        format!("{}{}.py", STUB_ROOT_PATH, self.module.replace('.', "/"))
    }
}

/// The standard-library stub modules of the Python pack.
pub const STUB_MODULES: &[StubModule] = &[
    StubModule {
        module: "typing",
        source: include_str!("../../../packs/python/data/stubs/typing.py"),
    },
    StubModule {
        module: "collections.abc",
        source: include_str!("../../../packs/python/data/stubs/collections/abc.py"),
    },
];
