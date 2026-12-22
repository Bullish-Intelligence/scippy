# Rust pack tier 1

Files and lines that make the tier 1 pack work:

- `packs/rust/pack.toml` (manifest, extensions, `[grammars.rust]`, `[symbols]`, `[namespaces] split_types = true`, `[paths]` templates `{path}.rs` / `{path}/mod.rs`, `implicit_roots = ["src"]`).
- `packs/rust/declarations.scm` (functions, structs, lets with value capture, parameters; `(identifier)` value references and `(type_identifier)` type references).
- `packs/rust/scopes.scm` (file scope, function scope with body inner, block scope in text order, `use a::b` and `use crate::a::b`, ignored module paths and `mod` names).
- `languages/rust/src/lib.rs` (embedded pack loading, project model module/identity naming, EngineLanguage virtual/outside identities).
- `languages/rust/build.rs` (embeds `packs/rust` once).
- Kernel changes used by the fixture: namespace sets on definitions/references (`namespaces.split_types`, `@reference.type`), lexical tie-break by scope depth for positional shadowing (`let k = k`), `let` value capture for own-value visibility, path templates and crate-root implicit root.
- Mixed-project support: `crates/scippy-core/src/cross_links.rs` resolves note links to Rust/Python documents; `crates/scippy-cli/src/registry.rs` and `crates/scippy/src/lib.rs` include all three packs.

Known defects (review of 2026-12-25, `docs/plan.md`). These give a wrong target, not a missing one:

- A name that a closure, `for`, `if let`, `match` or tuple pattern binds, or a type parameter, resolves to an outer item of the same name.
- The parts of `X::name` resolve as plain names, so an enum variant or `fmt::Formatter` can link to an unrelated item.
- Methods of `impl` and `trait` blocks, and items of inline modules, count as items of the file.
- A crate of a workspace is not a root of its own: `crate::` means the root `src` folder. `use log::x` links to a sibling file `log.rs`.

Not read at all: `use` groups, renames and globs, `self::` and `super::`, paths of three or more parts, enums, traits, constants, statics, type aliases, fields and variants.

Semantics still outside tier 1: type inference and method resolution on values, trait/impl method lookup, generic instantiation, macro expansion, `pub use` re-export chains, extern crate resolution and module declarations that are not files (`mod x { ... }` nested modules are treated as file scopes).
