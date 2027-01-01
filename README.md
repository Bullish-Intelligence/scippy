# Scippy

Scippy turns a folder of files into one loss-accounted fact set of definitions, references and
links, using data packs and one resolver. It is a Rust library and command-line tool. The full
target architecture is in [docs/design.md](docs/design.md), and the step-by-step build plan is in
[docs/plan.md](docs/plan.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Concept

A **pack** teaches Scippy one file type. It is a data folder with a manifest, a grammar name and
tree-sitter queries. A pack turns one file into **file facts**: scopes, definitions, references,
expressions and edges. The **kernel** is the one resolver. It reads the file facts of all packs
and gives every reference exactly one outcome: resolved, ambiguous with candidates, or unresolved
with a reason. The canonical result is a **fact set** of files, entities, sites, references,
relations, losses and diagnostics. The SQLite store, SCIP export and report are projections of
that fact set.

The working rules of the design are:

1. Per-file facts are pure: they depend on the pack, the path and the content, not on another file.
2. One resolver: no pack resolves its own references.
3. Honest outcomes: a missing target, a cycle or a limit is reported, never silently dropped.

## Current language support

Four packs are built in. Python is the most complete one. The Notes pack is early:
[docs/plan.md](docs/plan.md#review-of-steps-1-to-6) lists where it gives no answers.

**Python** is the folder `packs/python`: a table and tree-sitter queries. It reads `pyproject.toml`, resolves
absolute and relative Python imports across files, understands classes, inheritance, written types,
members and standard-library builtin stubs, and repairs the Python 3.14 syntax that the grammar
does not parse.

**Rust** (`packs/rust`) links names, paths and imports across the modules and crates of a workspace,
and the fields and methods that code reaches through a type, `self`, or a value whose type the code writes.
It infers no types. Loops, patterns and the closures of standard methods take the written type of
what they walk over; the result of a closure, for one, has no type. [RESOLUTION.md](packs/rust/RESOLUTION.md) has the list and the measured
accuracy.

A Python project with Rust code behind PyO3 gets links from Python to the Rust functions, classes and
members, through the module names that maturin and setuptools-rust write
([rules](packs/rust/RESOLUTION.md#native-modules)).

**Go** (`packs/go`) follows the Go specification for names, packages and `go.mod`, and reads written
types, so it links most fields and methods too. It does no inference of generic types.
[RESOLUTION.md](packs/go/RESOLUTION.md) has the list and the measured accuracy.

**Notes** (`languages/notes`) reads every `.md` file: headings, block anchors, front matter,
wikilinks and Markdown links, also to code. The legacy Stack Graphs Python pack, the TypeScript
pack and the Loci notes pack have been removed.

A note that git ignores is not indexed, whether a `.gitignore` in any folder of the project,
`.git/info/exclude` or your global ignore file names it. `.ignore` and `.lociignore` files count
too. By default these files hide no code.

`scippy.toml` in the project root can let them hide source code from every pack:

```toml
[code]
ignore_files = true
```

An ignored folder is then not walked at all, which saves time when it holds many files. The
patterns count also for files that git tracks, and generated code that git ignores disappears from
the index. A link from a note to an ignored file is `unindexed`, but a wikilink that names an
ignored file only by its name, in another folder, is `missing`.

A second working copy of a repository inside the project is not indexed, so no file is in the
index twice: a jj workspace other than the main one, such as a `projectman` lane below
`.workspaces/`, and a git worktree, such as those below `.claude/worktrees/`. The walk knows them
by their marks, not by their names: `.jj/repo` is a file, or `.git` is a file that points into a
`worktrees/` folder. A submodule and a nested repository are indexed. When the root of the project
is such a copy, it is indexed like any other project. A link from a note to a file in such a copy
is `unindexed`.

`metalayer check` says whether the index holds what a run would read now. It reports each file that
changed, disappeared or is new, also the settings, the ignore files and the manifests. It walks the
project to find the new files, so a new note that a `[[name]]` link reaches from another folder
makes the index stale. Some changes it does not see: a file that the run skipped and that is fixed
or removed, a new symbolic link, a file that is replaced by a link to the same content, a new folder
that cannot be read, and, for a link to a file that no pack indexes, a file that appears elsewhere or
becomes a folder.

An annotation follows a note by the id in its front matter, or else by its path. The id is the key
`id` in a block `loci`, or else the key `id`. `scippy.toml` can name other keys, the strongest
first. An unknown table or key in that file fails the run:

```toml
[notes]
id_keys = ["zettel.id", "uid"]
```

## Build and run the CLI

Use the repository development environment:

```sh
devenv shell -- cargo build --release -p scippy-cli --bin scippy
target/release/scippy index ./project --output ./index.scip
target/release/scippy languages
```

`--output` defaults to `index.scip`. `--max-file-bytes` and `--max-total-bytes` limit input;
`--strict` fails the run when input is lost; `--json` prints a machine-readable result envelope;
`--metalayer PATH` publishes the analysis to a SQLite database; and `--trace PATH` writes one line
for each reference. Exit code `0` means the run was complete and exact, `3` means it finished with
lost or inexact input, `1` means it failed, and `2` is a usage error. A Markdown file that is not
UTF-8 or is a symbolic link gives a warning and keeps the code `0`.

Run the tests with the development environment. After an edit, run the tests of one crate, or of
one name in it: `devenv shell -- cargo test -p scippy-engine cycles::`. The quick check is
`devenv shell -- scripts/verify.sh`; the full gate is `devenv shell -- testee verify`.

## Use the library

The workspace crates are:

- `crates/scippy-model`: shared vocabulary and record types.
- `crates/scippy-engine`: the data-driven parsing and resolution engine.
- `crates/scippy-core`: indexing pipeline, project discovery and SCIP encoding.
- `crates/scippy-cli`: command-line flags, printing and environment handling.
- `crates/scippy`: the library. It indexes a project, publishes it and runs `scippy index`.
- `crates/scippy-store`: the facts database, the identity database with the annotations, and the queries.
- `crates/scippy-scip`: the SCIP encoder.
- `crates/scippy-packs`: the packs that are data: it embeds `packs/python` and `packs/rust`, and lists
  the grammars. The one piece of language code is the repair of new Python syntax.
- `languages/notes`: the Notes pack, which is code.

A library caller opens a project, indexes it, and writes or publishes the result:

```rust
use scippy::{Databases, Scippy};

let indexed = Scippy::open("project").index()?;
indexed.write_scip("index.scip")?;
indexed.publish(&Databases::new("facts.db"))?;
# Ok::<(), scippy::Error>(())
```

The indexer reads each accepted file once, keeps the result loss-accounted, and writes the SCIP
index only after the caller's strictness policy passes. See [docs/design.md](docs/design.md) for
the target crate layout and [docs/plan.md](docs/plan.md) for the migration steps.
