# What the Go pack resolves

The pack follows the rules of the Go specification for names, and the types that the code writes. It
does no type inference beyond them, and it does not guess. A name that it cannot place has no target.

## Files

- `pack.toml`: the table. `[unit]` makes the files of a folder one package. `[types]` says what an
  index and a loop read from a slice, a map and a channel.
- `declarations.scm`: declarations, references, and the keys of literals.
- `scopes.scm`: blocks and the scopes of functions and types.
- `imports.scm`: the package clause and the imports.
- `types.scm`: written types and values.
- `manifest.scm`: the module path and the requirements of `go.mod`.

## Resolved

- **Declarations.** Functions, methods, types (struct, interface, other defined types, alias), fields,
  embedded fields, constants, variables, parameters, receivers, named results and type parameters.
- **Packages.** The files of a folder with one package name share their names, also a file that only a
  build tag selects: the declarations of one name are one entity. A test package (`x_test`) and
  `package main` are no target of an import.
- **Imports.** By the module paths of `go.mod`, with aliases, dot imports, blank imports and major
  version suffixes. A module outside the project has the package and the version of its
  requirement. The standard library is `github.com/golang/go/src`.
- **Local names.** Each block, and the implicit blocks of `if`, `for`, `switch`, `select` and the
  clauses. `a, err := f()` declares only what the scope does not hold yet. A receiver, a parameter
  and a result are visible in the body only.
- **Members.** Methods of a type in any file of its package, also of generic types. The fields and
  methods of embedded types, the smallest depth first, also through an alias. A defined type has
  the fields of the type that it is written as, at its own depth, and the methods of an interface.
  An interface has the methods of the interfaces that it embeds at its own depth. An embedded
  `error` hides a method `Error` that lies deeper. A value of a type parameter of a
  function has the methods of its constraint. The keys of a struct literal, also when the literal
  elides its type, at any depth. A key that starts lowercase in a literal of a type outside the
  project is a plain name. Struct and interface types without a name.
- **Types.** Written types of variables, fields, parameters and results, several results, `range`,
  index, receive, type assertions, type switches, conversions, `new`, `make` and `append`, calls of
  function values also through a named function type, instantiations such as `New[int]()`, and
  named types of slices, maps and channels.
- **Built-in names.** The code can declare `append`, `new`, `make` and every other name of the
  universe block. Their special values count only for the built-in ones.
- **Labels.** `break`, `continue` and `goto` find their label.
- **The go tool's ignores.** `vendor`, `testdata`, and files and folders whose name starts with `_` or
  `.`. Also `node_modules`.

## Not resolved

- A type that needs inference: a result that names a type parameter, such as `Pool[T].Get() T` or
  the `*Res` of a generic stream, the elements of a generic container, and a result of `min` or
  `max`.
- A constant that repeats the type of the line before it (`iota`): its methods are not found.
- A result of a function of a type parameter that has a constraint, also when only an argument of
  the result names it, such as `*Box[T]`.
- A range over a function (iterators).
- Methods that the standard library or a dependency declares: their members are not read. So a
  method of a project interface that a dependency's alias names is not found.
- Build tags have no meaning: the files of every build are indexed. A name that two of them declare
  has two targets.
- A name `true`, `false`, `nil` or `iota` that the code declares: the grammar reads each use as
  the built-in value, so it is no reference.
- A call of a function of the project that is named `new` or `make` with a composite literal as
  first argument: the grammar cannot parse it, and the file has a syntax error.
- The names of a dot import, when a later dot import of the same file is outside the project.
- A field that an unnamed struct type has from an embedded type.
- A variable of a `var` with several names and several values has no type.

## Measured

Compared with `scip-go` 0.2.7 on 2026-12-27, for the references that it links to a declaration in the
project. `scip-go` indexes one build for each module.

**First scores on unseen projects**, with the pack as it was before these projects were looked at
(prometheus is one release behind the newest, for the Go release here):

| Project | Files | Links | Right | Wrong | Missing |
|---|---|---|---|---|---|
| lo v1.53.0 | 46 | 16,127 | 98.80% | 0 | 193 |
| fsnotify v1.10.1 | 17 | 4,541 | 99.96% | 0 | 2 |
| gin v1.13.0 | 99 | 24,668 | 99.74% | 0 | 63 |
| zap v1.28.0 | 141 | 21,748 | 99.78% | 0 | 47 |
| grpc-go v1.86.0 | 1,075 | 360,238 | 99.49% | 0 | 1,830 |
| prometheus v3.16.0 | 710 | 464,159 | 99.46% | 6 | 2,491 |

After the fixes that they showed:

| Project | Right | Wrong | Missing |
|---|---|---|---|
| lo | 99.51% | 0 | 79 |
| fsnotify | 100% | 0 | 0 |
| gin | 99.83% | 0 | 43 |
| zap | 99.83% | 0 | 37 |
| grpc-go | 99.77% | 0 | 837 |
| prometheus | 99.97% | 0 | 148 |

The first projects that the pack was written with, chi v5.2.3, toml v1.5.0 and cobra v1.9.1, have
every link right. A project that the pack was not fixed on can give lower numbers than the second
table.

`fixtures/traps` holds legal but rare code that once gave a wrong target: declared built-in names,
defined types, embedded interfaces, `:=` in the header of a statement, and comments in odd places.
The fixes for it changed no score of the nine projects.

What is left: most are types that need inference or a dependency. `scip-go` also counts the
declaration of a type parameter of a receiver as a use of it, which Scippy does not.
