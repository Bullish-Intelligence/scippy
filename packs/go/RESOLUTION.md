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
  methods of embedded types, the smallest depth first. The keys of a struct literal, also when an
  element of a slice, an array or a map elides its type. Struct and interface types without a name.
- **Types.** Written types of variables, fields, parameters and results, several results, `range`,
  index, receive, type assertions, type switches, conversions, `new` and `make`, and named types of
  slices, maps and channels.
- **The go tool's ignores.** `vendor`, `testdata`, and files and folders whose name starts with `_` or
  `.`. Also `node_modules`.

## Not resolved

- A type that needs inference: the result of a generic function, the elements of a generic
  container, a function value that no type is written for, and `append`, `min` or `max`.
- A field of a literal that elides its type more than one level down (`[][]T{{{X: 1}}}`), or whose
  type is named elsewhere (`Things{{X: 1}}`).
- A range over a function (iterators).
- Methods that the standard library or a dependency declares: their members are not read.
- Labels.
- Build tags have no meaning: the files of every build are indexed.

## Measured

Compared with `scip-go` 0.2.7 on 2026-12-27, for the references that it links to a declaration in the
project.

| Project | Links | Right | Wrong |
|---|---|---|---|
| chi v5.2.3 | 8,290 | 100% | none |
| toml v1.5.0 | 8,205 | 99.95% (4 keys of nested elided literals) | none |
| cobra v1.9.1 | 14,189 | 99.97% (4 labels) | none |

The rules follow the specification, and these three projects showed what was missing, so another
project can give lower numbers.
