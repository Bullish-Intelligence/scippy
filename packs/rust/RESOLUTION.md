# What the Rust pack resolves

The pack is tier 1: it reads the code and the manifests, and it does no type inference. It follows the
rules of the language for names, and it does not guess. A name that it cannot place has no target.

## Files

- `pack.toml`: the table. `[modules]` names the words of a path and the files whose modules lie beside
  them. `[import-tree]` names the nodes of a `use`. `[targets]` names the nodes of a pattern.
  `[paths.manifests.packages]` names the keys of `Cargo.toml`.
- `declarations.scm`: declarations, patterns, parameters, visibility, and plain references.
- `paths.scm`: paths, fields of literals, `self.x`, the text of macro calls, and `use`.
- `scopes.scm`: scopes, modules, and `impl` blocks.

The rules are in `crates/scippy-engine/src/modules.rs` (modules, paths, imports, types) and
`packages.rs` (crates). They hold no language name: any pack with a `[modules]` table gets them.

## Resolved

- **Modules.** `mod x;` leads to `x.rs` or `x/mod.rs`, also with `#[path]`. `mod x { ... }` is a module of
  its own and does not see the names around it. `crate`, `self` and `super` work in every path.
- **Imports.** Groups, renames, star imports, `self` in a group, and `pub use` chains. A private name is
  not visible from outside its module.
- **Crates.** A crate can use its own library and the dependencies in its `Cargo.toml`. A dependency with a
  `path`, or with `workspace = true` and a `path` in the manifest of the workspace, leads to the crate in
  the project. Any other dependency lies outside the project.
- **Paths.** Each name is looked up in what the name before it stands for: a module, a type, or a crate.
  This covers variants, associated functions, constants and types, `Self`, type aliases, and
  `<T as Trait>::name`.
- **Types.** The fields and variants of a type, the names in its `impl` blocks in any file, and the default
  methods of its traits. A name of the type itself wins over one of a trait. The fields of a struct
  literal and of a struct pattern, and `self.field` and `self.method()`.
- **Local names.** Names that `let`, `if let`, `while let`, `for`, `match`, closures and parameters bind,
  from the place on where they are visible. Each `let` of one name is a symbol of its own. Generic
  parameters. A nested function does not see the variables around it.
- **Macro calls.** The text of a call is a list of tokens. The pack reads names, paths, struct literals,
  closures, `let` and `for` in it.

## Symbols

The names of an `impl Trait for Type` block stand under `` `<Type as Trait>` ``, those of an inherent block under
its type as written. A block whose type arguments are just its own parameters is for every form of the
type, so they are left out: `Stack#push()` in `impl<T> Stack<T>`, but `` `Stack<u8>`#len() ``.

## Not resolved

- A field or a method of a value other than `self`: `value.name` needs the type of `value`. This is most of
  what is missing.
- Names of macros, and items that a macro makes. The text of `macro_rules!` is not read.
- Bindings of a pattern inside a macro call, such as `matches!(x, Some(y) if y > 1)`. If a name outside the
  macro has the same name, the use in the guard links to that one.
- Attributes, lifetimes, labels, and the names in a format string such as `"{name}"`.
- The bounds in a `where` clause.
- `cfg` has no meaning: two versions of one item are one symbol with two places, and two items of different
  kinds are ambiguous.
- By convention, a name in a pattern that starts with an uppercase letter is a constant or a variant.

## Measured

Compared with `rust-analyzer` on 2026-12-25, for the references that it links to a declaration in the
project. `self`, `Self`, `crate`, `super` and operators do not count.

| Project | Links | Right before | Right now | Wrong before | Wrong now |
|---|---|---|---|---|---|
| Scippy | 57,967 | 37% | 84% | 1.5% | 1 link |
| stack-graphs (workspace) | 38,338 | 36% | 88% | 1.7% | 2 links |
| clap_builder | 12,044 | 22% | 82% | 2.3% | 0.8% |
| regex | 2,091 | 37% | 86% | 0.8% | none |
| ignore | 7,823 | 43% | 76% | 2.2% | none |
| serde_json | 11,684 | 22% | 83% | 1.3% | 3 links |
| indexmap | 10,425 | 28% | 83% | 1.2% | 6 links |

The rules were written with the first four at hand. The last three are a check afterwards. Right means one
right target. Items with several `cfg` versions are in neither column. The two links in `stack-graphs` are the
pattern of a `matches!`. All others that were read, in samples of up to 14 for each project, are places where
`rust-analyzer` names something else: `Self::Item` leads here to the type in the `impl` block and there to the
one in the trait, and it takes some local names for a macro or a module of the same name.
