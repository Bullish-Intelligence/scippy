# What the Rust pack resolves

The pack is tier 1: it reads the code and the manifests. It follows the rules of the language for names,
and the types that the code writes. It infers no type and it does not guess. A name that it cannot place
has no target.

## Files

- `pack.toml`: the table. `[modules]` names the words of a path and the files whose modules lie beside
  them. `[import-tree]` names the nodes of a `use`. `[targets]` names the nodes of a pattern.
  `[paths.manifests.packages]` names the keys of `Cargo.toml`. `[types]` names the standard pointers and
  wrappers by their paths.
- `declarations.scm`: declarations, patterns, parameters, visibility, and plain references.
- `paths.scm`: paths, fields of literals, the text of macro calls, and `use`.
- `types.scm`: the types that the code writes, and the values that have them.
- `scopes.scm`: scopes, modules, and `impl` blocks.

The rules are in `crates/scippy-engine/src/modules.rs` (modules, paths, imports, parts of types), in
`typing.rs` and `values.rs` (the type layer, which other packs use too) and in `packages.rs` (crates). They hold no language name: any pack with a `[modules]` table gets them.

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
  literal and of a struct pattern.
- **Type aliases.** An alias stands for its type, with the arguments of a written type in the places of
  the parameters of the alias. A parameter without an argument has its default, or no type. A field of a
  generic struct whose type names a parameter has no type for that parameter.
- **Values.** `value.field` and `value.method()` when the code writes the type of `value`: `self`, a
  parameter, a field, a `let` with a type, a struct literal, a call of a function or method of the project
  with a written return type, and chains of these. `?` and `unwrap`/`expect` take the value out of
  `Option`, `Result` and `anyhow::Result`, `.await` out of an `async` function, and `Box`, `Rc` and `Arc`
  pass a member on unless it is their own. A type parameter, also with a bound in a `where` clause, `dyn
  Trait` and `impl Trait` give the methods of their traits and of the supertraits. A standard type is known
  by its path, so a type of the project with such a name is its own type.
- **Parts of a value.** A loop variable, a name that a pattern binds, and a parameter of a closure have the
  type of their part, when the code writes the type of the whole:
  - A loop over a slice, an array, a standard collection, or a value of a written `impl Iterator<Item = T>`,
    also through `iter`, `iter_mut`, `rev`, `enumerate`, `keys`, `values` and the like. A map yields pairs.
  - Tuple, struct and enum patterns in `let`, `if let`, `while let`, `let else`, `match` and parameters. The
    fields of a struct and of a variant of the project come from its declaration. `Some`, `Ok` and `Err`
    come from the type of the value.
  - A parameter of a closure that a method of a standard type takes, such as `map`, `filter` or `and_then`.
  - An index of a standard collection. An index of a slice or a `Vec` can also be a range, which gives a
    part of it, so it counts only when the code shows a `usize`: a number, a written type, a cast,
    arithmetic with a number, `len`, or a position of `enumerate`.
  Which types, methods and closures these are, is the `[types]` part of `pack.toml`. A method of the name
  that the project adds to a standard type, in any `impl` block for it, stops the table.
- **Which method.** Rust tries a value as it is, behind `&` and behind `&mut`, and at each step the methods
  of the type before those of traits. A call has a link only when no other method can come first:
  - Only a function with `self` can be called on a value.
  - A method of the type itself has no link when a trait has one of the name that takes `self` another way.
  - Of several traits with the method, the one that the code of the call names counts. Else there is no link.
    A trait of the project takes part only if the file writes its name, or a star import stands around the
    call.
  - A method of an `impl` block for some type arguments, such as `impl G<u8>`, is for a value whose type
    arguments are written so. When they are unknown, there is no link.
  - An `impl` block for `&T`, `Box<T>` and the like comes before the methods of `T`: where one declares the
    name, there is no link.
  - Where an `impl<T> Trait for T` writes a method of a trait that a struct or an enum has, the call goes
    to that block. A call on a type parameter or a `dyn Trait` goes to the method of the trait.
- **Local names.** Names that `let`, `if let`, `while let`, `for`, `match`, closures and parameters bind,
  from the place on where they are visible. Each `let` of one name is a symbol of its own. Generic
  parameters. A nested function does not see the variables around it.
- **Standard macros.** The arguments of the macros that `[macros]` in `pack.toml` lists, such as `assert!`,
  `format!` and `vec!`, are read as expressions, and a format string reads the variables that it names.
  The value of the call has no type. A bare name is not taken for the standard one when the project
  declares a macro of that name, when the file imports it from another package or takes every name of
  one with `*`, or when the project has `#[macro_use] extern crate`. A `std::` path is always the
  standard one.
- **Other macro calls.** The text of a call is a list of tokens. The pack reads names, paths, struct
  literals, closures, `let` and `for` in it.

## Native modules

`exports.scm` and `[exports]` of `pack.toml` say what the Rust code gives Python with PyO3: which
manifests name a native module, which attributes export an item, which calls register it, and which
wrappers of a result type the binding takes off. The engine writes each module as a Python file that no
disk holds, and the Python pack reads it. A declaration of that file **stands for** a Rust declaration:
a Python reference that reaches it has the Rust entity as its target.

- **Module names.** maturin (`module-name`, else the library name, `manifest-path`, `python-source`),
  `tool.setuptools-rust.ext-modules`, and `RustExtension` in `setup.py`. The last part of the name is the
  name of one `#[pymodule]` of the crate. The package of the module is one folder of the project, and a
  Python file of the name wins.
- **Modules.** The function form: `add_class`, `add_function` and `add_wrapped` with `wrap_pyfunction!`,
  `add` with `get_type` or `wrap_pyfunction!`, `add_submodule` of a `PyModule::new` module, and a function
  of the project that gets the module. The `mod` form: `#[pymodule_export]` on `use` and `const`, the items
  of the block, and the body of `#[pymodule_init]`.
- **Classes.** `#[pymethods]` blocks, `#[new]`, getters and setters, static and class methods, class
  attributes, fields with `get` or `set`, the variants of an enum, and `extends`. Names follow `name` and
  `rename_all`. `create_exception!` declares a class, and has a Rust symbol.
- **Builds.** An item, a method, a field or a registration under `cfg` or `cfg_attr` has a link when it
  is the only candidate: whenever the Python code works, this item runs. It has none when a second item
  or registration has the name, when a base class has or may have the member, or when without it a star
  import, a built-in or an earlier definition gives the name.
- **What is not known.** A registration in an `if` or a loop gives no link. A value of `m.add`, and a
  name that a registration writes that is not read, is a name without a target. A module with a
  registration without a name that is not read, and a class to which a macro or a base outside the
  project can add, can have any name: Python finds no other meaning for a name that they do not declare.

## Implementations

- An `impl Trait for Type` block says that `Type`, a type of the project, implements `Trait`: an
  `implementation` edge, also for a trait outside the project whose path the code gives. A trait of the
  standard prelude that the code does not import, such as `Clone` or `Iterator`, has no edge.
- Each method of the block implements the method of the trait of its name, when the trait is of the
  project: an `override` edge.
- A trait with a supertrait, `trait B: A` or `where Self: A`, has an `implementation` edge to it.
- A `derive`, a macro, and an `impl` for every type with a bound (`impl<T: A> B for T`) give no edge.
  SCIP holds both kinds as `is_implementation`.

## Symbols

The names of an `impl Trait for Type` block stand under `` `<Type as Trait>` ``, those of an inherent block under
its type as written. Type arguments that are just parameters of the block or `'_` are left out:
`Stack#push()` in `impl<T> Stack<T>`, but `` `Stack<u8>`#len() ``.

## Not resolved

- A value whose type the code does not write: the result of a function outside the project that the table
  does not list, the value of a call of a macro, and `value.0`. A field or return type that names a type
  parameter, for the parts of that parameter. A method of a trait that returns `Self`, called on the trait.
- The parameters of a closure that a function of the project, or a method that the table does not list,
  takes. The result of a closure, such as the value of `map`, and `collect`.
- A name after `..` in a tuple pattern, and the names of an `or` pattern or a slice pattern.
- An index of a slice or a `Vec` whose type the code does not show, such as a result of a function
  outside the project.
- A method that `Deref` adds, or that a macro or a `derive` makes. A trait method on a type that a macro
  of the project can add items to.
- A value or a type that a macro can bind or declare again, because the macro takes its name as a whole
  argument. The macros of the standard library that only use a value, and those of logs, do not. The text
  of `stringify!`.
- A macro that takes a call apart is not seen. With `($a:ident . $m:ident ()) => { other.$m() }`, the call
  `redirect!(a.go())` still links to the `go` of the type of `a`.
- A type that two builds declare in different ways, such as two `mod` of one name under opposite `cfg`
  where one takes the type from another crate, and two type aliases of one name.
- The bounds of an `impl<T: A> B for T` are not checked: such a method competes with those of every type.
- `value.name` in another macro call, unless it stands at the start of an argument: `a.b.name` there has no link.
- A wrapper under a name that the pack does not list, such as `PyResult`.
- Names of macros, and items that a macro makes. The text of `macro_rules!` is not read.
- `matches!` is read as a list of tokens, and so is a call of a standard macro that is written with braces.
- Bindings of a pattern inside a macro call, such as `matches!(x, Some(y))`, except for the guard of
  `matches!`: in `matches!(x, Some(y) if y > 1)` the `y` of the guard is the one of the pattern.
- Attributes, lifetimes, labels, and the names in the format string of another macro.
- A bound in a `where` clause on anything but a type parameter or `Self`, such as `Vec<T>: A`, and a bound
  that a function adds to a type parameter of its `impl` block.
- A `{t}` in a format string can link to a `let t` that `cfg` turns off.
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
- Native modules: keyword arguments of native functions, `.pyi` stubs, `wrap_pymodule!`, items that a macro
  makes, and what a function returns that creates a module. A wrapper of the binding inside the
  arguments of a type alias of the project, such as `Alias<Py<T>>`, gives no result type in a file with a
  star import from outside.
