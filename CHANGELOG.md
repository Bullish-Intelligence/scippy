# Changelog

All notable changes to Scippy are in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.15.0] - 2027-01-01

Make each index of Rust code again: it has more links.

### Changed

- Rust: the arguments of standard macros (`assert!`, `format!`, `println!`, `vec!` and others) are read as
  expressions, so calls in them link, and so do the names in their format strings such as `{name}`. A part
  of a tuple by its position (`p.0.run()`) has its type.
- Limits: `matches!`, macros of other crates and calls written with braces are read as before, and so is a
  standard name in a project that declares a macro of that name. A `{t}` in a format string can link to a
  `let t` that `cfg` turns off.
- Indexing Rust code takes up to 20% more CPU time.

## [0.14.0] - 2027-01-01

Make each index of Rust code again, and of each project with a PyO3 module: it has more links.

### Changed

- Python and Rust: a Python reference to what a PyO3 module exports links to the Rust item: modules, functions, classes, methods, properties, fields, enum variants, and what a method returns. It needs the module name from maturin or setuptools-rust, and no built module and no `.pyi` stub. `create_exception!` declares a Rust class.
- Rust: a loop variable, a name that a pattern binds, and a parameter of a closure have a type when the code writes the type of the whole: a loop over a standard collection or a written `impl Iterator<Item = T>`, tuple, struct and enum patterns, and the closures that methods such as `map`, `filter` and `and_then` of standard types take. Their method calls and fields now have links.
- Rust: an index of a standard collection gives the element (of a `Vec` or a slice only when the code shows a `usize`, because a range gives a part), and `unwrap_or` and the like give the value. `map_err` and other methods that keep the value of a `Result` do so too.
- Rust: a generic type alias puts its arguments where its own parameters stand, also with defaults. Before, it took them by position, and a link could lead to the wrong type. An `impl<T> S<T, T>` block counts only for two arguments of one type. A path such as `S::new` links to nothing when blocks for different arguments give the name.
- Rust: bounds of a `where` clause on a type parameter count, and a trait implements its supertraits: an `implementation` edge.
- The links from Python to Rust have limits. Keyword arguments of native functions have no link, and `.pyi` stubs are not read. A member that code replaces at run time, such as with `monkeypatch`, keeps its link to the declaration. In a subclass with `__getattr__` over a native base, a method that exists only under a build condition can link to the base method.
- Indexing takes about 6 to 10% longer for a Rust project, and about 9 to 12% more for a project with a PyO3 module. Python, Go and notes take the same time as before.

## [0.13.0] - 2026-12-30

Make each index of Rust code again: it has more links. Make the index of each project again that has a lane or another second working copy inside it.

### Changed

- A second working copy of a repository inside the project is not indexed: a jj workspace such as a `projectman` lane, and a git worktree. Before, each of its files was in the index twice, and code could link to the copy. Submodules, nested repositories, and a project that is itself such a copy are indexed as before. A note link to a file in such a copy is `unindexed`.
- Rust: `value.field` and `value.method()` have a link when the code writes the type of `value`: a parameter, a field, a `let` with a type, a struct literal, a call of a function with a written return type, and chains of these, also through `?`, `unwrap`, `.await`, `Box`, `Rc` and `Arc`, and at the start of an argument of a macro call. A value of an unsure type has no link, and nor has a call where the code leaves open which of several methods Rust takes.
- Rust: in the guard of `matches!`, a name that the pattern binds is the one of the pattern. Before, it linked to a variable of the same name outside.
- A new edge kind, `implementation`: a type and the trait of an `impl` block of it, also a trait outside the project whose path the code gives. Each method of such a block has an `override` edge to the method of the trait, when the trait is of the project. SCIP holds both as `is_implementation`. `metalayer show` counts the new kind for every project, and `metalayer edges --kind implementation` lists it.
- Indexing Rust code can take more CPU time, up to about a fifth more on the projects that were measured.

## [0.12.0] - 2026-12-29

Notes can have more missing links than before: a path to a declaration or a line that is gone now counts.

### Changed

- Notes: the path of a source file in the text, such as `src/app.py::gone` or `src/app.py:999`, is a missing link when the file exists and the declaration or the line does not. Before, the index did not hold it. A path that names no file is still text.

## [0.11.0] - 2026-12-28

Make each index of notes again: tags have other symbols and places.

### Changed

- Notes: the case of a tag does not count, as in Obsidian: `#Project` and `#project` are one tag, in the text and in the front matter, and so is each part of a nested tag. The symbol and the name of a tag are in lower case. A tag with a capital letter gets a new symbol: make each index of notes again.
- `metalayer check` always looks for new files, new ignore files and new manifests, such as a `pyproject.toml` below the root. A new file that a run would read makes the index stale, also a note in another folder that a `[[name]]` link reaches. The command takes longer: about half a second more on a small project, and about one second more on 4,600 notes.
- `metalayer check` also lists a new file of a language that had no file in the revision.
- When the project cannot be walked, `metalayer check` reports a stale index if it already found a reason, such as an edit that made `scippy.toml` invalid, a changed SCIP file or a loss inside `--strict-scope`. It then warns, and `walk_error` in the JSON value says why it did not look for new files. Otherwise the command fails.
- `discover_files` also returns the manifests that a run reads.

### Removed

- The option `--discover` of `metalayer check`.

### Fixed

- Notes: a tag value of the front matter without brackets, such as `tags: a, b`, gives each tag, and not one tag with the comma in its name. A tag holds no white space, so `a b` is two tags too.
- Notes: a comment in the front matter is no part of a tag, an alias or an id. `#tag` where a list item starts, such as `[#a, #b]`, is still a tag. An id with a comment behind it changes to the id alone: the annotations of that note and of its headings and blocks become `orphaned`.
- Notes: a comma inside quotes no longer splits an alias in brackets.
- Notes: a tag of the front matter has the place of its own item, and no longer the first place where its text stands.
- Notes: the front matter of a note that starts with a byte order mark is read.
- `metalayer check` no longer reports a stale index directly after a run for a manifest that cannot be read.

## [0.10.0] - 2026-12-28

Symbols of Rust code change once with this release. Make each index again. In an identity store, the annotations of a renamed declaration can become `orphaned`: look at `scippy metalayer annotate status` after the next index.

### Changed

- Rust: the names in an inherent `impl` whose type arguments are just its own parameters or `'_` stand under the type without them: `Stack#push()` for `impl<T> Stack<T>`, and not `` `Stack<T>`#push() ``. Other `impl` blocks, such as `impl Stack<u8>` and `impl<T> Drop for Stack<T>`, keep their names.

### Fixed

- A file with a syntax error no longer stops a run with `invalid symbol`. The parser can go on with a name that it made up and that has no text: such a name is no declaration and no reference. The names in an `impl` block whose type is made up so are local to their file. The file is reported as before.
- A name or a version in a manifest that no symbol can hold, such as one that starts with a space, no longer stops a run. The run reports it and goes on without it.

## [0.9.0] - 2026-12-27

### Changed

- `metalayer check` reports a stale index after an ignore file was edited, removed or added. With `--discover` it also lists a new ignore file below the project root as `new`.
- On a database of 0.8.0, `metalayer check --discover` lists the present ignore files as `new` until the next index.
- The core reads `scippy.toml` and the ignore files. `LanguagePack::prepare` gets the table of the pack in place of the project root, `LanguagePack` has `ignore_files_by_default`, `PreparedPack::hides` takes a path and returns `bool`, and `discover_files` returns `Discovered`. `ScippyError::Config` reports a file that cannot be used.
- A table of `scippy.toml` for a data pack, such as `[python]`, fails the run when it has a key.

### Added

- The setting `code.ignore_files` in `scippy.toml` lets the ignore files hide source code from every pack. It is off by default. An ignored folder is not walked. The patterns count also for files that git tracks.

### Fixed

- A file in which many scopes bind a local of one name, such as 16,000 functions with a local `x`, no longer takes quadratic time.
- A scope with thousands of bindings of one name, such as many classes or assignments of that name, is indexed much faster. The output does not change.

## [0.8.0] - 2026-12-27

This release reads no database of an older version. The next `scippy index` rebuilds an older facts database. An older identity store is refused and stays as it is: move the file away to start a new one, or keep it with the scippy that wrote it.

### Changed

- The crate `scippy-metalayer` is gone. `scippy::index_and_publish` is the run of the command line, and `scippy::store` holds `FactsStore`, `Facts` with the queries, and `IdentityStore`. `ScippyError` has no variants for a store: they are in `StoreError`, and `scippy::Error` holds both.
- The facts storage format version is 20. The database holds the canonical `Snapshot`, one JSON text for each value. `revision.input_digest` is a digest of all facts, and there is no incremental publish.
- The identity store keeps an annotation for review (`ambiguous`, with the new place as a candidate) where it guessed before: an equal name in another file, or an equal heading under another parent, with other content.
- A renamed heading, and two equal headings that change places, keep their annotations. They get the state `moved`. A section of less than 10 words does not.
- An annotation waits for review when its text has a new place and other text has the old name.
- `metalayer check` and `explain` report a source file as `missing` when a folder of its path is a file now. Before, they failed.
- `scippy index --json` has no `graph_cache` and no `root_reuse`: no cache of that kind exists any more.
- `SCIPPY_IDENTITY_MIN_BODY_TOKENS` is gone.
- The shared types moved to the new crate `scippy-model`, which depends on no other crate of the workspace. `scippy-core` re-exports the ones that a pack and a caller of `analyze` need. `ProjectRelativePath::new` returns `PathError`.
- `AnalysisResult` holds one fact set: `snapshot()`, `report()`, `scip_bytes()` and `write_trace()`. The records with `documents()`, `references()`, `lost_files()` and the rest are gone, and so is `encode_scip`. The SCIP encoder reads the `Snapshot`.
- A language pack has one contract, `LanguagePack` with `PreparedPack`. A pack names the target of a reference by its document and declaration, not by a position in a text. `Engine`, `NativeAnalysis` and the `Native*` types are gone: the types are `PackInput`, `PackOutput`, `PackDocument`, `PackDeclaration`, `PackReference` and `PackLink`. A pack without analysis is not possible any more.
- The crates `scippy-python` and `scippy-rust` are gone. `scippy_packs::python()` and `scippy_packs::rust()` replace `PythonScippyPack` and `RustPack`, and `EngineLanguage` is gone. `LanguagePack::id` and `scip_language` return borrowed text.
- A Rust function inside a type or a trait has the symbol kind `Method`, and a type parameter is a local symbol.
- A name outside a Rust project has the symbol kind `Unspecified` (it was `Variable`), and the symbol of a module outside has the last part of its path as display name (it was empty).
- A trace line has three columns: the place, the outcome, and the targets or the reason.
- `SCIPPY_SHARD_LOG` is `SCIPPY_STAGE_LOG`. The stage of the warning `hierarchy-inconsistent` is `Resolve`.
- The tests build with the `dev` profile. The `gate` profile is gone. The new profile `fast` is an incremental optimized build for the edit loop.
- `--max-total-bytes` limits each language pack on its own. Before, many notes could use up the total and push out source files. The default for notes is 256 MiB.
- The limits that a pack suggests apply to the files of that pack only. `Config::limits` of the crate `scippy` is a `LimitOverrides`.
- A Markdown file that is not UTF-8 or is a symbolic link no longer changes the exit code of `scippy index` to 3. The run still warns, `input_complete` is false, and `--strict` fails.
- An import cycle or alias cycle with no target has the reason `cyclic` (it was `import-cycle`).

### Added

- A language pack can be data only: a folder in `packs/` with a table and queries. `scippy_core::DataPack` runs it, and the new crate `scippy-packs` holds the built-in ones and the list of grammars.
- For packs: `[unit]` makes the files of a folder share their top-level names (`@unit.name`), and an import can take its name from its target (`import.name "from-target"`, `paths.version_mark`).
- For packs: a manifest can be read by a grammar and a query, can give the prefix of the module paths of its folder, and can list the required packages with their versions. `module = "folder"` in `[symbols]` names a module by its whole path, and `paths.templates` can then be empty.
- The Go pack (`packs/go`): packages, `go.mod`, imports, and members through written types. It skips what the go tool skips.
- For packs: `types.base_members` lists what a base outside the project has (it replaces `ignore_bases`), `definition.bases "merged"` puts the members of the bases at the depth of the class, and `@expr.builtin` limits a rule to calls of built-in functions.
- For packs: `definition.unnamed` for a type that has no name, a written type on a class that an index and a loop follow, and `pack.skip_prefixes`.
- For packs: members declared outside their type (`@member-of`), `definition.also-reference`, `definition.redeclares`, `definition.element "by-position"`, `@reference.field`, container and cast expressions, `[types.call]`, and `class_order = "breadth"`.
- The path of a source file in the text of a note is a reference to the file, the line or the declaration: `src/app.py`, `src/app.py:12` or `src/app.py::Class.method`.
- A Rust pack. It follows modules, `use`, paths, patterns and generic parameters, links the crates of a workspace through `Cargo.toml`, and links the parts of a type that code reaches through the type or `self`. It does no type inference. `packs/rust/RESOLUTION.md` lists what it resolves and how it compares with `rust-analyzer`.
- A Notes pack (every `.md` file). It is early. `docs/plan.md` lists its known defects.
- Notes: the path of a `.go` file in the text of a note is a reference, as for `.py` and `.rs`.
- Notes: a `#tag` or `#area/sub` in the text of a note is the same tag as in the front matter.
- Notes: the reference links `[text][label]`, `[label][]` and `[label]` lead where the inline link leads.
- Notes: percent encoded bytes in the path and the place of a Markdown link are decoded.
- Notes: `scippy.toml` in the project root names the front matter keys that hold the id of a note: `[notes]` with `id_keys = ["zettel.id", "uid"]`. The default is `["loci.id", "id"]`. A file that is not valid fails the run, and `metalayer check` sees an edit of it.
- A link to a file or a folder that no pack indexes, such as an image, has the state `unindexed` and the reason `not-indexed`, not `missing`. Such a state depends on the files on the machine, also on git-ignored ones. `metalayer check` reports such a path when it goes away, and a file that appears at a path that a link names beside the note or from the root. That holds for a note and a link without its extension too. It does not search by name, so it misses a file that appears elsewhere for a wikilink.
- For packs: `[unit]` makes the files of a folder one module with one symbol, and `@member-of` puts a declaration into its type, also from another file. The store and the SCIP index follow: one annotation holds for a method that moves to another file of its unit, or whose type gets another name. Folders with one module path, such as copies of a module, each get their own symbols.
- For packs: a `[modules]` table turns on lookup in a tree of modules, and `(#adjacent? @a @b)` in a query keeps a match only when nothing but whitespace stands between two captures.
- The crates `scippy`, `scippy-scip` and `scippy-store`: a library facade, a SCIP encoder and a store over one canonical fact set. The store keeps an annotation on its code or note through edits, moves and renames, and leaves it for review when it is not sure. `Indexed::publish` binds and writes a run.

### Fixed

- The ignore files of a project hide notes by the pattern rules of git: `*.draft.md`, `out/*.md`, `**` and `!` lines work now, and `drafts/` counts at any depth. Before, some of these patterns hid nothing. Braces are plain characters, and a pattern that is not valid matches nothing. An ignore file that exists and cannot be read fails the run. They count in every folder, and the deepest one with a pattern for the path decides. After them come `.git/info/exclude` and the global ignore file of git. Before, only those of the project root counted. `PreparedPack::hides` takes `is_dir` and can fail.
- Notes: a heading has a symbol that ends in `#`, not `/`. Before, the heading `# b` in `a.md` and the note `a/b.md` had one symbol, which stopped the run. Names in symbols are no longer changed: `# x/y` gives `` `x/y`# ``.
- Notes: an `id` in another block of the front matter, such as `source:`, is not the id of the note.
- A symbol takes linear time in its length, not quadratic. `scippy_model::SymbolId::global` replaces `scippy_scip::global_symbol` and checks the parts of the symbol, not its text.
- Python: after an `if` with an `else` whose blocks all bind a name, the earlier import or binding of the name is no longer a candidate. A parameter and an annotated binding stay.
- Python: `:=` in a comprehension binds in the function or module around it.
- Python: a module of the project in the nearest root above the importing file wins over a standard library module of the same name. A module that the interpreter has loaded at its start, such as `sys` and `os`, always wins.
- Python: a subclass of a class that two branches declare inherits the members of each of the two. A later class statement replaces an earlier binding of its name, so `class A(A)` extends the earlier class and code below it sees the new one.
- Python: a keyword argument in a call of a model class, a `TypedDict` or a generic class such as `Item[int](value=1)` names the field.
- Python: a member of a builtin value or class, such as `text.join` or `str.join`, has the builtin symbol. Literals, comprehensions and annotations give the builtin class. Before, `spans.extend` on a list could reach a method `extend` of the project.
- Python: `super()` in a static method without a parameter names the member of each base class.
- A member that several classes of a union have is a union for any number of classes, and for related classes too. Before, more than four gave no occurrence.
- A member reference that needs the order of a class without one keeps the members that compete, and has `unordered: true`.
- Notes: `aliases: [..]` and `tags: [..]` in and below a `loci:` block of the front matter count. Before, only the lists with one entry for each line did.
- Notes: `[a]( http://x)` is no link, and `[[see](b.md)` is a Markdown link. The reason `note-link-invalid` is gone.
- A base class that adds no members, such as `Generic[T]`, no longer breaks the order of the class. Before, the members of many generic classes had no target: in `mypy` 6,021 references more resolve now.
- A file that a pack cannot analyze has a row with the reason in the facts. Before, it had none.
- The crates of the library, which no release has yet: `Indexed::scip_bytes` gives the bytes of the command line, `Snapshot::canonicalize` keeps the relations on their files, and a Rust project can be published.
- The SCIP index holds the links of notes to notes and to code. An embed has the read-access role.
- A link that leaves the project has the reason `outside-project`. Before, it could reach a file of the same name in the project. A Markdown link is a path and no longer searches by name.
- A link to a repeated heading reaches the one that it names, and each heading of a note has its own symbol.
- A link to a line of code reaches the declaration at the line. Before, it could reach a parameter.
- Links and headings in code blocks no longer count.
- A heading that is only a link, as in `# [[Home]]`, no longer links to itself.
- The run summary counts a resolved link of a note as resolved.
- A loop over an instance whose `__iter__` or `__aiter__` returns the instance ends with an unknown element.
- A method that returns its class with arguments that name the class, as in `A[Self, Self]`, no longer makes types that grow without end.
- A method that clears its receiver, as in `self = None`, declares the same fields in every run.
- Modules that import from each other no longer take exponential time. 24 modules that each import from the next two did not end; 200 take less than a second.
- A name that modules of an import cycle pass around reaches its declaration. Before, it was often `cyclic` or `partly-outside`, and a star import inside the cycle hid an earlier star import that has the name.
- The answers for types and names that depend on each other do not depend on the order of the files or of the references, also near the depth limit.
- A type that grows without end keeps its class. Before, one of the names in the cycle lost it. A type in a cycle holds 64 members at most, and a larger one is `too-deep`.
- `impl Self {}` in Rust no longer overflows the stack, and a type alias that leads to itself no longer slows each use of it. A chain of aliases of any length leads to its type.
- The digest of a body holds all text of a Python string. Before, it left out the text around an escape such as `\n`, so an edit there did not count. The digest of such a body changes once.
- Programs that open a new facts database or identity store at the same moment now take turns. Before, one of them could fail at once with "database is locked" or "not a Scippy metalayer database".
- A module whose file starts with blank lines keeps its names. Before, `module.name` and an import of the name had no target.
- A member of a value with several types, as in `value: A | B`, has the ambiguity `union` again, and the SCIP index has one occurrence for each candidate, up to four. Before, it had none.

### Removed

- Options and output fields that did nothing: `--jobs`, `--project-root-only` and `--roots-links-only`; `project_root_only`, `roots_links_only`, `bounded`, `bounded_by_kind`, `unjoined_end_kinds`, `multi_target` and `search_work` of `scippy index --json`; `limited` of references, relations and supports; `root` and `real_path` of files; `root_set.shards`; `anchor` of edges; and the edge kind `alias`. A script that passes one of the options fails with a usage error.
- Remove the hidden flag `scippy index --reuse-unchanged-roots`. A script that passes it now fails with a usage error. Delete the flag from the script.
- Remove the Stack Graphs Python path and the four fork dependencies. The Scippy Python pack is now the only Python engine. Delete the `--engine` flag, the Python/TypeScript/Loci registry choices, the graph cache, root reuse, the resolve memo and `Session`, the resolver limits and their flags and environment switches, and the Stack Graphs binding engine, cache, scheduler and tests. The Python pack now owns its builtins and stub data under `packs/python/data`, its project model and symbol naming, and embeds the whole `packs/python` folder once.
- Remove the TypeScript and Loci packs with their tests, fixtures and golden files, the `scippy notes` command, `docs/notes-protocol.md` and `scripts/loci-oracle.sh`. The note identity family and its unit tests remain.
- Move to tree-sitter 0.27.3 and tree-sitter-python 0.25.0. An unknown query predicate or directive is now a load error, a grammar that the runtime rejects reports its pack, grammar and accepted ABI range, and the receiver queries handle leading comments with the newer grammar. Python 3.14 `except` lists and t-strings now parse without repair; the type-parameter default repair remains.
- Replace the README with the design concept and current usage, remove `PORTFOLIO.md` and Loci/TypeScript documentation, remove references to documents that are not in the tree, and ignore `target*/` build output directories.

## [0.7.0] - 2026-12-20

This release has a break of the library API. It raises the facts storage format version from 15 to 17 and the identity store version from 1 to 2. The next `scippy index` rebuilds an older facts database and migrates the identity store, with a `.bak-v1` copy.

### Changed

- `scippy metalayer export` and `scippy metalayer explain` add `unordered` to each reference: `true` or `false` for an `ambiguous` reference, `null` for every other outcome. `true` means that the choice needs the order of a class that has none. This is an additive change: `format_version` stays 1. The text form of `explain` adds ` unordered` for a `true` value. The schemas `export.value.json` and `explain.value.json` now list `ambiguity` and `unordered`.
- `Metalayer::publish`, `publish_with_identity`, and `publish_with_identity_ids` no longer take SCIP bytes. They read the bytes from the result. The new method `AnalysisResult::scip_bytes` encodes the result once and keeps the bytes, so the publisher and the file writer share one encoding that always belongs to the result. `AnalysisResult::encode_scip` still encodes again and returns a copy.
- `Metalayer::publish` refuses a request with `PublishOptions::record_strict` when the result lost input. It returns `ScippyError::Incomplete` and writes nothing. The revision table adds `CHECK (strict = 0 OR input_complete = 1)` as a backstop. Facts storage format 17 is not released, so it changed in place and stays 17: a version 17 database from an earlier build has no such check until it is rebuilt.
- `--strict` and `--strict-scope` now exclude each other: the two flags together are a usage error (exit code 2). Before, the selection silently narrowed `--strict`. `Strictness::from_flags` returns an error for the pair. Use `--strict-scope .` for the whole project.
- A `--strict-scope` selection of the whole project (`.`) now records `strict` as true in the revision, because it refuses exactly as `--strict` does. A selection of a part of the project still records `strict` as false.
- The `--strict-scope` output no longer lists a diagnostic with no path for a loss at a path. Such a diagnostic cannot say which folder it belongs to, so the output listed the diagnostics of other folders and hid the loss line with its real path. Now the output names the loss with its path, and a diagnostic with no path appears only for a loss of the whole run. The decision to pass or refuse does not change. This applies to `index --strict-scope` and to `metalayer check --strict-scope`.
- A run that `--strict-scope` refused now puts the lost files, the diagnostics, and the losses inside the selection in `error.strict_scope` of the `--json` error envelope. Before, the envelope had the error kind only, and the lost input showed on the standard error stream only.
- Heading locators use a length-prefixed encoding: `h2:<n>:<len>:<ancestor>…<len>:<text>#<ordinal>`. Before, `A/B > C` and `A > B > C` had the same locator, so the second heading got no entity. The identity store moves to version 2. The first command that writes a version 1 store copies it to `<name>.bak-v1`, then rewrites each heading locator and veto in one transaction. Entity ids and annotations do not change. A row that the migration cannot parse keeps its key and gets an `ambiguous` outcome. A read command on a version 1 store still reports `identity-schema-mismatch`. To roll back, restore the `.bak-v1` copy with the previous scippy.
- The core computes the C3 order of each class once per run and stores the result. Before, each member lookup computed it again, and shared ancestors repeated the work.
- An inconsistent Python class hierarchy or a cycle now gives the warning `hierarchy-inconsistent` and chooses no order. A member reference that needs the order keeps its graph target, or stays ambiguous. Before, the index used the depth-first order. TypeScript keeps the depth-first order. The new method `Analysis::hierarchy_failure` sets the behavior of a pack.
- A language pack now prepares its configuration before discovery. `LanguagePack::prepare` returns a `PreparedPack`, or a `PrepareError` for a malformed required configuration. `walk_rules`, `extra_files`, `input_limits`, and `support_inputs` moved to `PreparedPack`, and native analysis (`analyze`) moved there too. The core prepares every enabled pack, also a pack that finds no file. An invalid Loci vault manifest now fails the run with `ScippyError::Prepare` for every set of files, before the run reads or writes any output. Before, the error showed only when the project had a Markdown file, and a strict run with only Python files published. `ExtraFiles::state` and `NativeInput::extra` are gone.
- `IndexRequest::root_mode` and `AnalysisSnapshot::root_mode` replace the two root booleans. The database keeps its two columns.
- A root that a pack cannot list (`root-unavailable`, `root-list-failed`) now makes the input incomplete. A strict run refuses it and keeps the previous revision and SCIP file.
- Input loss is explicit. `AnalysisSnapshot::lost_input` lists an `InputLoss` for each lost file, each manifest or support file problem, each unlistable root, each unusable name, and each error diagnostic that no producer explained (`unclassified-error`). One function, `lost_inside`, decides completeness for the run, for `--strict-scope`, and for publication. `INCOMPLETE_CODES` is gone. A loss at a path overlaps a selection when either path is a prefix of the other by whole segments, and a loss with no path overlaps every selection. A name that is not UTF-8 is now a loss at its parent folder, not a loss with no path.
- The `--strict-scope` result keeps `lost_files` and `diagnostics` and adds `losses` (`path`, `reason`).
- A Python reference that needs the order of a class with no C3 order (`hierarchy-inconsistent`) is now `Ambiguous { kind: Competing, unordered: true }`. Before, the union marking could make it a union with one occurrence for each candidate. The run now reports `analysis_exact: false`. The field `unordered` of `ReferenceOutcome::Ambiguous` and `StoredOutcome::Ambiguous` carries the cause, and the facts database adds the column `reference.unordered`. A `Competing` reference of another cause leaves `analysis_exact` as it is. TypeScript output does not change.
- `ReferenceOutcome` has one shape for each outcome: `Resolved { target, limit }`, `Ambiguous { candidates, kind }`, `Unresolved { reason }`, and `Bounded { bound }`. `AnalysisReference::limited` and `ReferenceRecord::limited` are gone: the limit belongs to a resolved outcome. `AmbiguityKind` is `Competing` or `Union`. The union flag of the reconciler now reaches the snapshot and the database. `analysis_exact` follows from the outcomes.
- `scippy metalayer export` and `scippy metalayer explain` add `ambiguity` to each reference: `competing` or `union` for an `ambiguous` reference, `null` for every other outcome. The publish key and the input digest include it.
- The storage format version is 17 (it was 15). It adds the table `lost_input` and the columns `reference.ambiguity` and `reference.unordered`. A check constraint requires `ambiguity` for `ambiguous` rows only.
- `analyze` is now the only analysis entry point. It returns an `AnalysisResult`, which replaces `IndexData` and `AnalysisSnapshot`. The functions `index`, `index_project`, `index_project_with_snapshot`, and `index_project_for_publish` are removed. Each publication encodes SCIP once. The output does not change.
- `Strictness::check` is now the only strictness check. `IndexRequest.strict` is removed, and `publish` no longer takes a `strict` parameter. `PublishOptions.record_strict` only records `revision.strict`.
- The native adapter and Stack Graphs now use one outcome function. Native references add no `multi_target` counts, and the native report has no `unjoined_end_kinds`. Native trace lines end with `joined=N targets=[..]`.
- Each language pack now returns a `PackOutput`, and the merge follows the registry order. Two packs with the same document path give an internal error. Two packs with different content for one external symbol also give an internal error. The output does not change.
- Types now refuse invalid states. `ReferenceOutcome::Resolved { limit }` and `StoredOutcome::Resolved { limit }` hold a `KeptBound` (`work`, `queue-length`, or `arena-cells`), so `Resolved { limit: Some(Failed) }` cannot exist. A search that panics is still `Bounded { bound: Failed }`. `ReferenceOutcome::Ambiguous` and `StoredOutcome::Ambiguous` hold `Candidates`, which has two entries or more. Reading a snapshot or a database that breaks either rule fails with an error. The text forms do not change. The facts database and the output do not change.
- `InputLoss::reason` is the enum `LossReason`, not a string. Its `code()` is the code of the diagnostic that reports the loss, and the database and the output keep that text. `InputProblem::new`, `InputProblem::at`, `InputLoss::at`, `InputLoss::at_text`, and `InputLoss::run` take a `LossReason`. `LostFile::reason` is a `LossReason` too. `UNCLASSIFIED_ERROR` and the function `file_status` are gone: use `LossReason::UnclassifiedError` and `LossReason::file_status`. A stored loss with an unknown reason fails to read.
- `encode_calls` (the test seam of the `test-support` feature) takes the project root and counts the encoder calls of that project from any thread. Before, it counted the calls of the current thread only.
- The minimum Rust version is 1.88 (it was 1.85). `rust-version` in `Cargo.toml` and the toolchain row of the README name it. The code uses let chains, which need Rust 1.88. Edition 2024 alone needs Rust 1.85. Cargo now refuses an older compiler. The workspace was built and tested once with Rust 1.88 (`cargo test --workspace --locked`).

### Fixed

- A rebind no longer orphans an `ambiguous` entity because its candidates bound to other entities. Before, a heading with equal twins stayed `ambiguous`, and the same run minted entities for the twins. A later run with a changed input bound the candidates to those new entities, left none, and the entity became `orphaned`, so the pending review vanished. Now the entity keeps the outcome `ambiguous` with no candidate, the shape that the identity migration gives. It stays flagged in later runs until `annotate accept` or `annotate reject` clears it. An entity that was not `ambiguous` keeps its old behavior.
- An older facts database no longer loses its facts to a refused run. Before, `scippy index` dropped and rebuilt a database of an older format version before it checked the root set. A run for another project root then wiped the database of the first project, and a later refusal of the identity store left the facts database empty. Now the rebuild checks the stored root set, and then opens the identity store, before it drops anything. A refusal keeps the old database as it was. `--replace-root-set` still allows another root set. A root set that the old format cannot give is not a refusal.
- `scippy metalayer show` and the other read commands on a database that a newer scippy wrote now say `use a newer scippy, or delete the database`. Before, they advised `scippy index` to rebuild it, but `index` refuses a newer database.
- `scippy index` no longer turns a conflict of `--project-root-only` and `--roots-links-only` into the default mode. The command prints the error and exits with code 2. The option parser already refused the pair, so no input changes its result.
- A Loci extra root now reports the input that its lister drops. Before, the lister dropped these files with no loss: a folder that it cannot read, a name that is not UTF-8, a name with a backslash, a note that it cannot read when `binary_sniff` is on, and a note over every size cap. The run said `input_complete: true`, and `--strict` passed. The same file in the vault was a loss. Now each case is a loss with the code and the scope of the vault walker: `unreadable-directory` at the folder, `non-utf8-path` and `invalid-path` at the parent folder, `unreadable-file` and `file-too-large` at the file. A name that is not a note and that no claim names is still not input.
- One constructor makes a lost input. `InputProblem::new` and `InputProblem::at` make the loss record and its diagnostic together, and `lose` on `IndexReport`, `ExtraFiles`, and `NativeOutput` takes only an `InputProblem`. A producer can no longer emit a loss with no diagnostic. The `losses` field of `ExtraFiles` and `NativeOutput` is private, and `InputProblem` has no public fields. `ExtraFiles::with_shards` makes an `ExtraFiles` with shards. Every producer of the core, the Python pack, the TypeScript pack, and the Loci pack uses it. The output does not change, except for the new Loci root losses.
- The identity store migration from version 1 to version 2 now rewrites `outcome.candidates` of each ambiguous heading with the same rule as the locator keys. Before, a migrated store kept version 1 candidate keys. Then `annotate accept --candidate <version 2 key>` failed, and `annotate reject` wrote vetoes with version 1 keys. A candidate that no locator translates keeps its key, and the entity stays `ambiguous` for review. The version 2 store is not released, so the version 1 to version 2 step changed in place. The first `index` after the upgrade still rebinds, because the version 2 keys change the input digest. An ambiguous entity whose candidates are bound to other entities then becomes `orphaned`, as it does in any run with a changed input.
- A strict run that refuses no longer creates or overwrites the `--trace` file. `analyze` writes no file now: the result keeps the trace lines, and the new method `AnalysisResult::write_trace` writes them. `index_and_publish` calls it after the strictness check passes. A library caller that sets `IndexRequest::trace` must call `write_trace` itself. The graph cache and the stored memo are caches, not output, so a refused run can still update them.
- A Python class such as `class Q(Generic[T], Base[T])` no longer gets a false `hierarchy-inconsistent` warning, and neither do its subclasses. CPython leaves `Generic[...]` out of the base list when a later base has type arguments, or when the bare `Protocol` is a base. The Python pack now says so through the new hook `Analysis::omitted_supertypes`, and the core leaves the supertype out of the order of the class. The inheritance edge stays. `Protocol[T]` needs no such rule: CPython keeps it in the base list. A real failure still warns, such as `class Bad(Generic[T], Base)` with no type arguments on `Base`. The query capture `@supertype.arguments` marks a supertype that has type arguments.
- Two Python declarations with one class symbol no longer merge their supertypes for the method resolution order. Before, `if`/`else` branches `class Compat(Mixin)` and `class Compat(MixinImpl)` gave `Compat` and its subclasses a false `hierarchy-inconsistent` warning, and `self.m()` changed from `Mixin#m` to a union. `class A` followed by `class A(A)` gave a false cycle. Now the first declaration that names a supertype gives the order, and a supertype that is the class itself is dropped, because it names the earlier declaration. The overrides, the inheritance edges, and the union checks still use the supertypes of all declarations. The new hook `Analysis::redeclaration` sets the behavior of a pack. Its default is `Redeclaration::Merge`, so TypeScript declaration merging does not change. A real failure in the declaration that gives the order still warns.
- A Python method with `@staticmethod  # comment` or `@builtins.staticmethod` is now a static method with no receiver. Before, only the exact text `@staticmethod` counted, so the first parameter of such a method stayed a receiver. The pack now reads the decorator expression, and it also accepts `@(staticmethod)`.
- The test `super_in_a_static_method_is_not_the_receiver` now checks the exact result, and a new test checks that the core source names no Python node kind.
- `scippy metalayer export` accepts a file with no module site. A project-root `__init__.py` has no module symbol, and `scippy index` accepts it, but the export failed with the error kind `export-module`. A document now has zero or one module site, and two module sites still give `export-module`. A site of any kind may have `container: null`, which means the document root. A `container` that is not null must still name an enclosing site of the same file.
- `scippy metalayer export` adds `limited` to each reference. A resolved reference whose search stopped at a limit has the bound name (`work`, `queue-length`, `arena-cells`, or `failed`). Every other reference has `null`. Before, the export dropped the field, and a reader could not tell which resolved references came from an incomplete search. This is an additive change: `format_version` stays 1. `explain` and `export` now share one function for the reference fields, and the `explain` output does not change.
- A NUL byte in a Loci heading, footnote id, or HTML id no longer makes `NoteSource::parse` refuse the note. Before, one such note refused the whole reset of the notes index, and `scippy index` accepted the same note. The boundary check keeps the rule for the heading level only. A NUL in a tag or an alias already passed.
- A Loci extra root now accepts a note whose name holds a newline, as the vault walker and the `VaultPath` of loci-core do. Before, the lister of a root reported `invalid-path` for it, and the vault walker indexed the same name. A name with a backslash is still `invalid-path` in both.
- `.loci/vault.toml` that is a folder, or any other entry that is not a file, now fails preparation with `vault-manifest-invalid: vault.toml is not a file`. Before, the Loci pack turned itself off with no message, so the run dropped every note and reported success. A project with no `.loci/vault.toml`, or with a `.loci` that is not a folder, still has no vault.
- `scippy index` prepares each pack once. Before, the command line prepared every enabled pack to ask for its input limits, and the run prepared them again, so the Loci vault was read twice. `IndexRequest::limit_overrides` (new type `LimitOverrides`) lets the run take the limits from the packs that it prepares, with the flags on top. The limits and the output do not change.
- Four scans no longer grow with the square of the input. The output does not change, byte for byte. (1) The identity assignment of a document with many declarations in one container built a list of all siblings for each declaration: a note with 16,000 headings took 15 s. The new method `ProjectModel::reads_siblings` lets a pack that ignores the list skip it, and the Loci pack does. (2) The container of each definition site now comes from one pass over the sorted sites, and the scan stays for extents that are not nested. (3) `merge_stubs` finds the document of a stub through a map. (4) The inline tag scan finds the start of the line from the previous tag, so one long line of tags costs one pass.
- The identity store migration from version 1 to version 2 makes the copy `<name>.bak-v1` under the write lock, with the SQLite backup API, and only when the store still has version 1 after the lock. Before, the copy ran before the lock, so an open that lost a race could replace the backup with a migrated file. The copy goes to a temporary file first.
- The identity store migration holds its own copy of the version 2 rule for the heading key and of the version 1 split of a container. A later change of the live rule cannot change what the step writes.
- The identity store migration now always shows an untranslated key in the review list. The key is a row that it cannot parse, or a veto with more than 12 `/` after the note id. An `orphaned` entity gets the `ambiguous` flag. Before, the flag was dropped for any entity that had an outcome. An `ambiguous` or `moved` entity keeps its row. A veto with more than 12 `/` still stays as it was and blocks nothing.
- `annotate accept` clears the flag of an `ambiguous` entity that has no candidate, and `--candidate` is refused for it. Before, the flag with no candidate could not be accepted.
- The container of a locator joins the display names so that different lists give different text. A name with U+001F or U+001E has U+001E before each of them, and the list of one empty name is U+001E alone. A name with neither joins as before. `Locator::containers` returns `Vec<Cow<str>>`.
- A heading shows its path with `\` before each `/` and `\` that a name holds, so `A/B > C` shows as `note.md#A\/B/C` and `A > B > C` shows as `note.md#A/B/C`. Before, both showed as `note.md#A/B/C`. A locator with the plain text of a heading with a `/` still names it when the escaped text names no heading.
- The atomic writer of the SCIP file no longer removes a file that it did not create. Before, the temporary name was `.<output name>.scippy-tmp-<process id>`, and the cleanup after a failed write removed that path even when `create_new` had failed because the name was taken. A file with that name was deleted, and the write failed with `AlreadyExists`. Now the name has a process-wide counter, a taken name moves to the next counter value (up to 64 tries), and the cleanup removes only the file that the call created. The mode of the output still follows the umask.
- The atomic writer of the SCIP file and of the `--trace` file works for an output name of any length that the file system takes. Before, the temporary name held the output name, so an output name of 236 to 255 bytes failed, and the error named the output. The temporary name is now `.scippy-tmp-<process id>-<count>`, and an error that belongs to the temporary file names it. After the rename, the writer syncs the output folder. `--trace` now goes through the same writer, so a failed write keeps the old trace file. A kill between the creation of the temporary file and the rename leaves that file in the output folder. The run does not clean it up: delete a `.scippy-tmp-*` file by hand when no `scippy` process runs there.
- The hash of a manifest and the text that the parser reads are now the same bytes. Before, the run hashed the support files at the start and read each manifest again when it parsed it, so a manifest that changed in between had a hash that did not describe the parsed text. The run now reads each manifest once.
- A reference that reaches one global declaration and a document-local symbol of another document now resolves to the global declaration. Before, it was an `ambiguous` outcome with one candidate. The local symbol is no target, and `ambiguous` needs two candidates.

## [0.6.1] - 2026-12-01

### Changed

- Buffer the cache codec streams (64 KiB) between bincode and zstd. This cuts codec CPU time about five times. Output bytes are unchanged.

## [0.6.0] - 2026-12-01

### Added

- `scippy index` keeps the resolve memo in the graph cache file and reuses it in the next run. Before, only a library `Session` had a memo, and it lived in one process. A run with a graph cache now loads the memo of each root, pack, and shard, and it searches again only the references whose lookups changed. On pydantic, a run after a one-file edit took 12.1 s of CPU, down from 73.6 s. The output equals a cold index, byte for byte. The memo needs no flag: it is on whenever the graph cache is on. `SCIPPY_RESOLVE_MEMO=off` turns it off. The memo works with root reuse: a root that the fingerprint matches is reused and keeps its memo row, and a root that misses loads the row. A `Session` run still indexes every root. The row follows the rules of the cache (the executable, the byte cap, the least recently used rows). It has a generation number, and a write replaces the row in one transaction and skips when another run wrote a later generation. A row that fails a check is a cold start, never a wrong result. The text report prints `resolve memo: N references reused, M searched`, and `index --json` has `value.resolve_memo`. The new report items are `IndexReport::memo_runs`, `IndexReport::memo_reused`, `IndexReport::memo_searched`, `ShardRun::loaded_generation`, and `ShardRun::saved`. See the README, "The stored memo".

## [0.5.0] - 2026-12-01

### Changed

- Root reuse is now on by default. Before, it needed `--reuse-unchanged-roots`. A run with the graph cache on saves the output of each root and takes it again when the fingerprint matches. A warm run with no change took 38.8 s with the flag off and 5.4 s with it on. The output is the same with reuse on or off, byte for byte. A run with no graph cache (`--no-graph-cache`) indexes every root, as before, and prints no `roots:` line. Add `--no-reuse-unchanged-roots` to index every root with the graph cache on. The old flag `--reuse-unchanged-roots` is still accepted and changes nothing. In the library, `IndexRequest::reuse_unchanged_roots` is now `true` by default. It has an effect only when `graph_cache` is set. A run with a `Session` memo never reuses a root, because a reused root would skip the resolution that fills the memo. A run that reuses roots now prints `roots: N reused, M indexed` in the text report, and `index --json` has `value.root_reuse`.
- The metalayer publish rewrites only the files that changed. It was all-or-nothing: any change deleted and inserted every row. The `file` table has the new column `digest`, a SHA-256 over all that the snapshot says about the file: its file row (with the content hash), its document, its references with their resolved targets, and its edges. The publish compares the new digests with the stored ones. It deletes and inserts the rows of the changed, added, and removed files, and it derives `file_reference` for those files only. It rewrites the global symbols by name, so each symbol keeps its row while a file names it, and the unchanged files keep their keys. It rewrites the diagnostics, the support files, and `root_member` in full. The facts equal the facts of a full publish of the same snapshot, apart from the row ids. The publish stays one transaction and keeps the revision rules (one revision, the next id, the publish key, the flags). The publish runs in full for a new database, for another tool version, and for a large change (more than 16 files and more than a third of the files). An error in the incremental part rolls it back and runs the full publish. The storage format version is 15 (it was 14). A database with version 14 is rebuilt by the next `scippy index`, so that run publishes in full. The read commands refuse it with `schema-mismatch` until then. The golden files hold `schema_version` 15.
- `SCIPPY_SHARD_LOG=1` prints the publish stages `plan`, `delta_delete`, `delta_symbols`, and `delta_insert`. An incremental publish prints them in place of `clear`, `inserts`, and `indexes`.

### Added

- Add tests that show the root fingerprint covers TypeScript roots, and that a shadow in a transitive dependency root misses every root that loads the shadowed file. The tests found no gap in the fingerprint.

## [0.4.1] - 2026-11-30

### Fixed

- A run with `--roots-links-only` keeps the root of each file of an extra root. Before, the run had no shard, so `root_member` held only the project root. In `scippy metalayer export`, every note and link-target stub of a root had the root `""`, as a file of the vault. Now `root_member` lists the roots, and each file has the root of a full run. A link-target stub of a Python or TypeScript file also keeps its real path. The storage format version does not change. A database that a links-only run wrote before this fix has the old values until the next `scippy index`.

## [0.4.0] - 2026-11-30

This release has a break of the library API and two raises of the storage format version (12 to 14). A facts database of an older version is rebuilt by the next `scippy index`.

### Added

- A run with no change keeps the previous revision. Each publish now computes a publish key: a SHA-256 of everything that a publish writes (the facts of the snapshot, the SCIP bytes, the input digest, the run options, the tool version, the storage format version, and the flags). The revision stores it in the new column `revision.publish_key`. When the key equals the key of the stored revision, the publish deletes no row, inserts no row, and writes no new revision. The revision keeps its id and its `created_at`. The text report prints `metalayer revision: N (kept: nothing changed, publish skipped)`. `index --json` has `value.metalayer.publish_skipped`, and the schema `index.value.json` requires it. The exit code and the `--strict` and `--strict-scope` results do not change. The identity store binds as it does for a full publish with an equal input digest. The new library items are `Published::skipped` and `Publication::skipped`. See the README, "The metalayer".
- Add `scippy index --reuse-unchanged-roots` (library: `IndexRequest::reuse_unchanged_roots`). It is off by default. With the graph cache on, the run saves the output of each shard (the facts and the raw bindings of one root) in the graph cache file, keyed by a SHA-256 fingerprint of the whole index context, and takes it again when the fingerprint matches. A hit skips the load, parse, graph build, and resolution of the shard. The stages over all documents still run. The fingerprint covers the executable, the pack, the rules and queries, every option and limit, and, for the shard and its dependency closure, the values that the project model gives (resolver globals, shadowing file, provided files, dependency edges) with the content of each file that the shard loads. It does not hash all manifests or all paths, so a change in an unrelated root keeps the other roots. The SCIP bytes and the facts equal those of a clean run. The text report prints `roots: N reused, M indexed` and one line for each root. `index --json` has `value.root_reuse` when the flag is on. The new report items are `IndexReport::root_reuse_enabled`, `root_reuse`, `root_reuse_hits`, and `root_reuse_misses`, and the type `RootReuse`.
- Add `scippy index --roots-links-only`. The run finds the extra roots as a full run does, and the Loci pack resolves links against the file lists of the roots. The Python and TypeScript packs index the project root only: no file of a root is parsed or resolved, no root manifest is read, and the run has no shard. A link from a note to a file of a root resolves, and the file is a stub document. A Markdown note of a root is a note as usual. The mode does not make `input_complete` false. The flag excludes `--project-root-only`, and the default does not change. The new library items are `RootMode::LinksOnly`, `RootMode::from_flags`, `IndexRequest::roots_links_only`, `IndexRequest::root_mode`, and `ScippyError::InvalidRequest`.
- `index --json` has `value.roots_links_only`. `metalayer show --json` has `value.roots_links_only`, and the text form has the line `roots_links_only`. The schemas `index.value.json` and `show.value.json` require it.
- Add `Session`, an opt-in library object that keeps resolution results between calls of `index` in one process. A call after an edit searches again only the references whose lookups changed. The output equals a clean index, byte for byte. `Session::index` takes the arguments of `index`. `Session::take_runs` returns a `ShardRun` for each shard, with the counts of reused and searched references. `Session::retained_bytes` estimates the memory of the memo, and `Session::forget` drops it. The memo is in memory only. It has no persistence, and `scippy index` does not use it. A change of the resolve limits, the rules, the grammars, the dialects, the external assets, or the support files drops the memo of the shard, and the shard searches every reference again. The memo has one entry for each root, pack, and shard, so Python and TypeScript do not evict each other. The probes of all references share one table with one signature for each probe. See the README, "Session", and the docs of the `session` module.
- Add `scippy index --strict-scope PATH_PREFIX` (repeatable). The run fails only when it lost input inside the selection: a lost file, or an incomplete-input diagnostic with a path inside it. A diagnostic with no path applies to every selection. `index --json` has `value.strict_scope`. `scippy metalayer check --strict-scope PREFIX` checks a stored revision. The new library items are `Strictness`, `Scope`, `ScopeResult`, `check_snapshot`, and `check_view`.
- Add dependency aliases. `[dependency_aliases]` in `vault.toml`, and the key `dependency_aliases` of a root (`[[root]]` or the roots file), map a dependency name to a root name. An alias settles a name that two roots declare, so the Python pack keeps the link and the run stays complete. A root without an alias keeps the old behavior. A value that names no root refuses the vault. The new library items are `DependencyAlias`, `ExtraFiles::aliases`, and `Manifest::aliases`.
- Add the warning `root-overlap`. The Loci pack emits it for each root that lies inside another root, found by canonical real path and by device and inode. It names both roots and does not change `input_complete`. A file that both roots list stays in the inner root only.
- Add the publish stages `key`, `indexes`, and `derive` to `SCIPPY_SHARD_LOG=1`.
- `SCIPPY_SHARD_LOG=1` also prints one `stage` line for each step of the stages over all documents of a pack: identities, reconcile, inheritance, and finish. The line has the wall time, the CPU time of the thread, and the number of calls. See the README.
- `SCIPPY_SHARD_LOG=1` also prints `stage` lines for the rest of a run: the discovery and the extra-root listing, the native pack and the Loci pack steps (listing, analyze, resolve), `merge_stubs`, the stale and lost-file checks, the SCIP encoding, the publish steps (clear, inserts, check, rebind, commit), and the SCIP file write. See the README.

### Changed

- Breaking change of the library API: `index_and_publish` takes a `&Strictness` in place of the `strict` flag.
- The storage format version of the facts database is 13 (it was 12). It adds the column `revision.roots_links_only`. A database with version 12 is rebuilt by the next `scippy index`. The read commands refuse it with `schema-mismatch` until then. The golden files hold `schema_version` 13.
- The storage format version of the facts database is 14 (it was 13). It adds the column `revision.publish_key`. A database with version 13 is rebuilt by the next `scippy index`, so that run publishes in full. The read commands refuse it with `schema-mismatch` until then. The golden files hold `schema_version` 14.
- The bulk insert of a publish is faster. It drops the secondary indexes before the inserts and builds them again before the commit, in the same transaction, and it derives `file_reference` with a query that finds the link and embed edges once. The facts equal the facts of the previous build, row by row. The publish stays one transaction, and a reader sees the old revision or the new one. The hash of the publish key runs on up to 8 threads.
- A native pack (Loci) now runs on one extra thread, beside the stack-graphs packs, when `--jobs` is 2 or more. The Loci pack read nothing that the Python and TypeScript packs make, so the run no longer adds its time to the wall time. The pack keeps its own report, trace, and capture, and the run merges them after the other packs. The `.scip` file, the trace, the report, and the facts are unchanged. `--jobs 1` runs the packs one by one, as before. `SCIPPY_SHARD_LOG=1` prints two new `stage run` steps: `packs` and `native_wait`.
- The diagnostic `root-name-collision` now has the path of the `pyproject.toml` of the root that declares the dependency. It had no path.

### Fixed

- Fix a superlinear step in the stage "identities, reconcile, finish". For a member reference with no known receiver, `Inheritance::select` scanned every class and every member owner of the project, and it computed the ancestors of each class, for each such reference. The cost of the stage grew with the number of references times the number of classes. On mypy (187 files), the step took 15.1 CPU s of 16.4 for the stage. On a vault of 4 roots (926 documents), it took 61.6 CPU s of 65.1. The step now walks the subclasses of one owner, and it keeps the result for each owner set. The stage takes 1.4 CPU s on mypy and 3.4 CPU s on the vault. The SCIP bytes and the facts are the same as before.
- Fix the slow republish of the facts database. The publish deleted every fact row by row, because foreign key enforcement was on, and it updated every index. A warm publish of the mypy corpus took 40.7 CPU seconds, against 7.1 for the first publish. The publish now turns enforcement off outside the transaction, so `DELETE FROM` empties each table at once. It runs `PRAGMA foreign_key_check` before the commit, and a dangling key fails the publish and rolls it back. A warm publish now takes 6.0 to 6.2 CPU seconds. The commit stays atomic, and readers still see the old revision or the new one.

## [0.3.3] - 2026-11-29

### Added

- Add `scippy index --project-root-only`. The run indexes the project root and ignores every extra root: the `[[root]]` tables and the `roots_file` of a Loci vault. The Loci pack does not parse them, does not read the roots file, and does not check the roots. The Python and TypeScript packs find no manifest of a root, because only the roots of a vault name one. The discovery rules, the ignore file, and the id templates of the vault still apply to the project root. A link that would reach an extra root has the state `missing`. The root set key stays the canonical project root, so a run without the flag can follow on the same database with no `--replace-root-set`. The flag is for a consumer that needs the notes only: a vault that adds 56 code repositories as roots indexes in seconds with it. This is an interim measure until an incremental index exists. The new library items are `IndexRequest::project_root_only`, `RootMode`, `NativeInput::root_mode`, and `Settings::read_with`.
- `index --json` has `value.project_root_only`. `metalayer show --json` has `value.project_root_only`, and the text form has the line `project_root_only`. The schemas `index.value.json` and `show.value.json` require it.

### Changed

- The storage format version of the facts database is 12 (it was 11). It adds the column `revision.project_root_only`. A database with version 11 is rebuilt by the next `scippy index`. The read commands refuse it with `schema-mismatch` until then. The golden files hold `schema_version` 12.
- The language-pack methods `walk_rules`, `support_inputs`, and `input_limits` take a `RootMode` argument.

## [0.3.2] - 2026-11-29

### Added

- Add the siteman documentation site and GitHub Pages deployment.

## [0.3.1] - 2026-11-29

### Added

- Add a Nix flake that builds the `scippy` binary. Build it with `nix build .#default`. The flake exposes `packages.<system>.default` and `packages.<system>.scippy`. The Nix build does not run the tests. The Testee task `opt:nix-build` builds the package on request.

## [0.3.0] - 2026-11-29

### Added

- `scippy metalayer export --db DB --json` prints one object with the `files`, the definition `sites`, the `references`, and the `edges` of the revision. It reads one revision in one read transaction, prints no source text, and never truncates. A site has an `id`, a `kind` (the kind of the declaration at the site, such as `field` for `self.x = 0`), a summary `extent`, a `body`, and a `container`. A Python function or class with decorators starts at its first decorator. A section covers its heading line to the next heading of the same or a higher level. `files[].root` is the longest shard of `root_set` that holds the path, or the empty string. The command checks the export before it prints: the error kinds are `export-extent`, `export-container`, and `export-module`. The schema is `schema/metalayer-v1/export.value.json`. See the README, "The export". `format_version` stays 1.
- The Python declaration query captures the decorated definition (`@decorated`). The declaration fact carries a summary extent and a body range. A Loci section carries its extent and its body. None of them change a span, an identity digest, or a resolution. `NativeDeclaration` has the new fields `extent` and `body`.
- A union gets one occurrence for each candidate. When a reference is ambiguous and every candidate is a method, an attribute, or a property of a class of the project, the index now holds one occurrence for each candidate, all at the same range, in the order of the symbols. This is a union: `e: ListExpr | TupleExpr` then `e.items`, an `isinstance(x, (A, B))` guard, or an override chain. The set must have at most 4 candidates, and no two candidates may have one owner class. The owner classes can be related by inheritance (the inheritance data of `inherit.rs`, with transitive bases). A method override chain (`ChainedPlugin.report_config_data` and `Plugin.report_config_data`) names every override, because the static type of the receiver decides the right one. This holds when the receiver is not the own object of a method (`self`, `cls`, `super()`): the own object gets one target by the order of the classes (see the entry about the combined policy). When two owners are related, the set must be an override chain from one base: every candidate is a method of one name, and one owner is a base of all the others. A related set of attributes, or a method set with no common base, stays ambiguous. Module-level names, mixed kinds, members of external classes, two members of one class, and sets of more than 4 candidates keep the old result: no occurrence. **Several occurrences can share one range.** The SCIP specification (`scip.proto`, message `Occurrence`) allows it: it asks an indexer to bundle information of one symbol into one occurrence and says nothing against several symbols at one range. Occurrences of one document are not required to be unique by range. The trace marks such a reference as `union` instead of `ambiguous`. `references_ambiguous` still counts it, and the new `references_union` (a part of `references_ambiguous`) counts the unions. In `index --json` the field is `value.references.union`. The metalayer store is unchanged in kind: the reference row stays `ambiguous` with its candidates, and the `occurrence` table (its key holds the symbol) gets one row for each candidate. `metalayer explain --to SYMBOL` lists the site as `ambiguous` for each candidate. Ambiguous references with no occurrence, before and after the override chains: mypy 30 and 5, pydantic-ai 36 and 10, stdlib 41 and 26, celery 8 and 0, scrapy 4 and 1, rich 1 and 1 (120 and 43 in all). Strict (exact) recall and precision do not move. The oracle reports covered recall (see `scripts/oracle/RESULTS.md`).
- An attribute override chain gets one target. When every candidate of an ambiguous reference is an attribute and the owner classes form a chain (each pair is related by inheritance), the reference resolves to the annotated declaration (`x: T`, `x: T = v`, or `self.x: T = v`), else to the most derived store. The language pack marks the annotated names with the new `@annotated` capture. A tie keeps the reference ambiguous. This is the rule of a type checker for the declared type. On the six oracle corpora it adds 49 exact positions that scip-python has, and it loses none.
- The oracle (`scripts/oracle/`) tells exact from covered. Exact: Scippy has one symbol at the position and it matches (the strict numbers, as before). Covered: Scippy's set holds the scip-python target. A position with several Scippy symbols is its own named number (`multi_symbol`, with `multi_covered`, `multi_not_covered`, and `multi_owner_class_coarse`), and it is never an exact match. New named numbers `covered_recall_pct` and `covered_precision_pct`. `gate.py` allows several symbols at one occurrence and prints their count against the baseline. It fails when a set is not a true union: a symbol that is no member of a class, more than 4 symbols, two symbols with one owner class, or owner classes related by inheritance when the set is not an override chain (all methods of one name, one owner is a common base of all the others, and every other owner descends from it). `owners.py` reads the base classes from the sources of the corpus and from both indexes. `difftool.py` lists the multi-symbol occurrences of the candidate with the reason. Unit tests cover the metrics, the gate, and the owner relation.

### Changed

- The storage format version of the facts database is 11 (it was 10). It adds the table `site`. A database with version 10 is rebuilt by the next `scippy index`. The read commands refuse it with `schema-mismatch` until then. The golden files hold `schema_version` 11.
- The accuracy oracle has the class `sp_wrong` and the named number `sp_wrong` (scip-python wrong or coarse). The function `sp_wrong_cause` in `scripts/oracle/analyze.py` runs after all other plausible classes and before real wrong. It has five named rules, and each reads the source text: `sp_class_pattern_keyword` (`case C(a=a)`: the keyword names an attribute of `C`), `sp_module_for_name` (the first binding of a name is an import, and scip-python gives the module), `sp_import_first_binding_other_module` (`from .a import X` after `from .b import X`), `sp_local_class_owner` (a member of a class in a function), and `sp_class_cell` (`__class__` that a method assigns). Real wrong falls from 44 to 0 on pydantic-ai and from 9 to 0 on stdlib. It stays at 2 on celery, and mypy, rich, and scrapy stay at 0. The strict and covered numbers do not change. Unit tests cover each rule and a case that it must not hide. See `scripts/oracle/RESULTS.md`.
- The fork pin moves to `f051ca6` (`5105b5a` plus one test fixture). The Python rules model the scope of a name in two steps: the scope that owns a name is static, and the binding comes from the flow (`552c3a4`, `e92fcaf`, `4e7ad8f`). A method no longer sees the names of its class body. A case pattern inside a list pattern reads at the statement, and the value of `a if c else b` is the value of both branches (`2fdf026`). A NamedTuple instance unpacks by the position of its fields (`205880f`). An annotated attribute store keeps its annotation route only (`5105b5a`). The numbers and the review are in `scripts/oracle/RESULTS.md`. The golden of `index` holds `arena_cells_max` 1683 (it was 1667), and a reference to a class body name from a method is no longer `not-targetable` (the rules find no path).
- Scippy chooses one target for a member reference by one combined policy (`inherit.rs`, `select`, `order_by_mro`). The language rules return the members of all base classes. For the own object of a method (`self`, `cls`, `super()`), the C3 order of the class (the method resolution order of Python) picks one target: an annotated member in a base class first, else the first class in the order that owns a candidate. For `Request.attributes` in the body of a subclass, or `other.attributes`, the receiver is not the own object. A receiver that is a base class with overrides below it gives a union of the overrides (at most 4 owners, one common base). An attribute chain gives one target: the annotated declaration first, else the most derived store. One `@annotated` capture marks the annotated names. The captures `@own.member` and `@own.object` give the fact `own_members` (the own object of a method). On the six oracle corpora (against a fresh run of `ab0128d`): exact recall mypy 94.27 to 94.37, rich 97.18 to 97.66, stdlib 98.16 to 98.17, scrapy 96.87 to 96.89, celery 97.87 to 97.89, pydantic-ai 96.25 to 96.42. Real wrong after `sp_wrong`: celery 2 to 1, the others 0. Ambiguous references: mypy 208 to 225, stdlib 38 to 42, pydantic-ai 138 to 144. Five locations where scip-python agrees with an old external target lose it (the old rules leaked the names of a class body into a method), and `mypy/server/update.py:1168:12` is ambiguous now because its set was no override chain. See `scripts/oracle/RESULTS.md`.
- The default `max_work` is 2,000,000 (it was 1,000,000), also in the help text of `--max-work`. The scope model of the fork adds work to some searches. The reference `link.stamp` in `celery/canvas.py:682` needs between 1,000,000 and 1,250,000 units and hit the old limit. In celery, the references that stop at a limit change from work 13 and queue-length 5 to work 0 and queue-length 20 (18 to 20 in all); no other corpus has a bounded reference more than before.
- The oracle gate has a new baseline: the run `merge5-f051ca6`. The allowlist is empty, because the gate compares with the new baseline. The older baselines stay in `ORACLE_DIR/baseline-df9cecaa` and `ORACLE_DIR/baseline-ab0128d`.
- The fork pin moves to `6c1b28c`. The fork stops the member route of a store from looping through the class (`056ae90`): `super().__new__` in a class with the base `dict` gives `dict.__new__` only. It hoists every local binding of a function (`5cf9449`, see the entry about the reconciler below). It decides the return annotations that name no class in the graph (`e27e46a`). The allowlist (`scripts/oracle/gate-allow.txt`) loses the two celery R4 lines and gains 9 stdlib H1 lines for `xml/dom/expatbuilder.py` (`self.document.doctype.entities` has no project target in scip-python).
- The fork pin moves to `32b5325`: `object` comes after all other base classes at every level, and a call of `super()` follows a generic base class. In `argparse.py`, `super(ArgumentParser, self).__init__` is `_ActionsContainer.__init__` again (the allowlist line is gone). 34 `super().__init__()` locations get the project target that scip-python gives (pydantic-ai 31, mypy 2, stdlib 1). Strict recall: pydantic-ai 96.0400 to 96.2331, stdlib 98.0304 to 98.0320, mypy 94.2590 to 94.2603. No new real wrong target. Two celery locations (`celery/canvas.py:1352:35`, `:1354:23`) changed from resolved to ambiguous. The pin `6c1b28c` resolves them again, so they are no longer in the allowlist. Every class reaches `object` from its self scope now, so `self.__dict__` and similar members resolve in more places.
- Accuracy on the six oracle corpora with the fork pin `e945e1d`, the kind A identity merge, and the function rule, against `df9cecaa` (see `scripts/oracle/RESULTS.md`). Ambiguous references: rich 18 to 1, stdlib 155 to 88, celery 58 to 24, mypy 339 to 313, pydantic-ai 175 to 149, scrapy 12 to 5. Real wrong: celery 17 to 2, stdlib 10 to 9, mypy 0 and rich 0 stay. Strict recall rises on every corpus. One known loss: `argparse.py:1887:48` (`super(ArgumentParser, self).__init__` with two bases) now names `object.__init__`, because the base class search of the fork is depth first and reaches the implicit `object` of the first base before the second base. The gate allowlist (`scripts/oracle/gate-allow.txt`) lists the other changed locations with a reason each.
- The reconciler has no function rule. The fork pin `6c1b28c` hoists every local binding of a function (`5cf9449`), so a name that a function binds is local to the whole function, and a path that bypasses the binding no longer reaches a binding outside the function. The rule of the reconciler (142 lines in `reconcile.rs`) is gone. The fork rules of `e945e1d` could not hoist the binding: the stitcher dropped the hoisted path as a similar path of the flow path. Each hoisted definition is a node of its own now, so the path stays.
- The fork pin moves to `e945e1d`. The fork now stores source info in a compact form (`a7ef937`), so `anchor_from_info` takes the source info by reference to the stored value. The fork also adds Python rules for names in a target of a tuple or list assignment, a dotted name in a string annotation, `nonlocal`, a local variable in a function body, and the store forms of the stores pattern (`1d4de04` to `ff50f41`).
- A variable or a field that rebinds a class or a function of its own container shares the symbol of that class or function. Before, `Future = _asyncio.Future` after `class Future`, and `self.plain = v` next to a property `plain`, were two entities, and a reference to the name had two targets and was ambiguous. A field takes the members of its class as siblings. The shared symbol keeps the kind of the class or of the function (`Class`, `Function`, or `Method`), and its facts (digests) come from the class or the function, also when the variable comes first in the file.
- The accuracy oracle (`scripts/oracle/`) reports named numbers: strict recall and precision, owner-class coarse, import-prefix convention, same-name other class, and real wrong. It reads a top-level module name of scip-python without backticks (`dataclasses/Field#`), and it has the classes `sp_first_binding` and `sp_builtin_type_attr`. On the standard library, wrong targets fall from 131 to 10 with no change of Scippy output. New: `track.py` (per-class CSV and deltas), `gate.py` and `run_gate.sh` (regression gate, not part of `pm verify`), `difftool.py`, `fetch_corpora.sh` (pinned corpora, now with scrapy 2.6.3 and celery 5.3.6), and `README.md`.
- The lookup of the build threads runs at most `AHEAD` files ahead of the merge, where `AHEAD` is 4 times the build threads and at least 16. Before, the lookup queued every file at once, and up to 177 of the 187 graphs of mypy waited for the merge together, 23 to 26 MiB each. The file that the merge needs is always in the window, so the merge never waits for a file that the lookup did not reach. The `.scip` and `--trace` files do not change. Peak memory on mypy, graph cache off, one run each: 3.91 GiB with 1 build thread, 4.36 GiB with 2, 4.70 GiB with 4, and 5.47 GiB with 8 (7.67 GiB before). On rich it is 1.03 GiB and on stdlib 2.81 GiB with 8 threads (1.25 and 3.35 GiB before). A test builds 100 files behind a slow first file at 2 and 8 threads and with a cold and a warm graph cache.
- The memory estimate of a shard for the scheduler rises with the build threads up to 1.5 times for its growing part (it was 2 times), because the window lowered the measured ratios to 1.12, 1.20, and 1.40 for 2, 4, and 8 threads.
- The Python rules set no scope depth cap (`max_scope_depth: None`). The cap of 1 changed no position in the `.scip` file of rich, stdlib, and mypy, and saved no time. The `--trace` file of rich and mypy is the same. On stdlib it differs in 242 of 88,832 lines: the counts `ends` and `shadowed` of 234 resolved references and 6 bounded references (the targets are the same), and 2 references that were `not-targetable` with the cap are `bounded` without it.
- `BindingRules::max_scope_depth` is gone. The fork engine no longer has the scope depth cap (`StitcherConfig::with_max_scope_depth`), and no pack set it. A pack that built `BindingRules` with this field must drop it.
- `resolve` starts as many threads as it can and continues with fewer when a thread cannot start, as the build already did. When no thread starts, the calling thread resolves the references. Before, a thread that could not start stopped the run with a panic.
- The fork pin moves to `4e20bf8`, with three speed changes that keep the output. The join test of the stitcher reads the leading symbols of each database path from a table (`804ae65`). `can_be_shadowed` walks the edges in place, with no copy (`95dbbe2`). The vendored `tree-sitter-graph` formats each statement text once per stanza and remembers the value of an inherited scoped variable for each node (`8c068ea`). The `replace` function borrows its cached regex (`c5b3a6e`). On mypy at one build thread and one resolve thread, one run each, the user-space instructions fall from 995.8 to 840.9 billion (-15.6 percent). At default threads they fall from 1032.2 to 843.1 billion (-18.3 percent). Wall time and user time were not compared: the machine was under load. The search cost `arena_cells_max` in `--json` falls by 489 cells in the golden files (1168 to 679, and 2156 to 1667), because the join test no longer reverses the precondition of each candidate in the search arena; the golden files hold the new values. The `.scip` and `--trace` files of rich (at `09371f7`) and mypy (at `8c068ea`, the same change set without the `replace` borrow) are equal to the files of the previous pin, except for the version string.

### Fixed

- The two tests of `check --project-root` and `check --root` no longer share the directory `check-root`. Run as threads of one process (`cargo test`), they moved the same directory and failed in 6 of 6 runs. Nextest runs each test in its own process, so the gate did not show it.
- The peak memory of the build threads in this file and in `README.md` and `scripts/oracle/RESULTS.md` is in GiB, not GB. The text about `arena_cells_max` says "a few cells": one cell in the fixtures, 286 cells on rich.

## [0.2.0] - 2026-11-22

### Added

- `scippy notes` resolves trusted, source-bound note facts in a persistent JSON-lines worker.
- Incremental note updates trace successful lookups and lookup misses. Atomic batches invalidate affected references.

- `scippy index --build-threads N` builds the graphs of the files of one shard on `N` threads. The default is the rule of `--resolve-threads`: `--jobs` divided by the number of shards that run at once, at least 1. A file builds without any other file, so workers parse the files and build the graphs of the files that the graph cache lacks, each in a stack graph of its own. The main thread looks the files up in the cache, adds each graph to the engine in file order, and stores each new graph in the cache in file order. The compiled TSG rules are shared by all workers (`Arc` and `OnceLock`: `StackGraphLanguage` is `Send` and `Sync`), so a rule set compiles once. A file that fails to build gives the same `bind-error` diagnostic at every thread count, and a panic in a worker ends the run with that panic. The `.scip` and `--trace` files are byte-identical at 1 and 8 threads, with the graph cache off, cold, and warm, and equal to the files of the previous release on rich, stdlib, and mypy. Wall time on 8 cores (shared machine, graph cache off): rich 10.9 s to 5.1 s, stdlib 57.4 s to 37.6 s, mypy 94.3 s to 43.1 s. The peak memory rises: rich 0.55 to 1.25 GiB, stdlib 2.20 to 3.35 GiB, mypy 4.01 to 7.67 GiB. The estimate of a shard for the scheduler rises with the build threads, up to 2 times for its growing part. `--build-threads 1` keeps the previous memory and takes 5% to 8% longer than the previous release (one run each).
- `scippy index --resolve-threads N` resolves the references of one shard on `N` threads. The default is `--jobs` divided by the number of shards that run at once, at least 1, so the shard threads times the resolve threads do not exceed `--jobs`. The fork pin moves to `dc75eb5`, which adds `PartialPaths::freeze` and per-thread overlays of the frozen arenas. Each thread takes chunks of 16 references and writes each result to the slot of its reference, so the `.scip` and `--trace` files are byte-identical at 1 and 8 threads and equal to the files of the previous pin. Wall time at `--jobs 8`, one shard, graph cache off: rich 13.1 s to 10.7 s, stdlib 112.1 s to 59.7 s, mypy 189.9 s to 95.9 s. Peak memory: mypy 4.20 GB to 4.16 GB, stdlib 1.59 GB to 2.33 GB. A test checks that 1, 2, 4, and 7 threads give equal bindings.
- `scippy index --json` reports the cost of the searches in `value.references.search_work`: `searches`, `work_total`, `work_max`, `queue_length_max`, and `arena_cells_max`. The stitcher already counted this work and Scippy dropped it. The values hold no time. They are the same for each run and each `--jobs`. The change is additive: `format_version` stays 1, and the JSON Schema needs no change because it allows additional properties. The golden files of `index` hold the new block.
- The Python pack repairs three constructs of Python 3.14 that `tree-sitter-python` 0.23.5 rejects, and gives the warning `repaired-syntax` instead of `syntax-error`: PEP 758 `except A, B, C:` and `except* A, B:` (the commas become `|`), PEP 750 `t"..."` (the prefix becomes `f`), and PEP 696 type parameter defaults (the default is blanked, so the names inside it get no occurrence). On `semantic-views`, 17 files that Scippy skipped now index.
- A test in `opt:slow` guards the search of an annotated factory chain. The fixture `annotated_chain` has a chain of six factories with `-> Address` and 20 member chains. It asserts 0 bounded references and the target of each use. With the fork pin `cda555a` it fails with 20 bounded references. It also bounds the search work (total 135,000 and largest search 2,800; measured 106,270 and 2,259). With `cda555a` the total is 18,091,672, so the bound fails on its own.

### Changed

- The engine builds the graph of each file in a stack graph of its own and then loads it, as it loads a graph from the cache, also with one build thread. Before, a build wrote into the stack graph of the engine, and only a cache hit loaded a stored graph. Now a cold cache, a warm cache, and every number of build threads give the same engine. The `.scip` and `--trace` files do not change. The search cost `arena_cells_max` rises by a few cells: by one cell in the fixtures (2155 to 2156 in the golden files `index-incomplete.json` and `index-published.json`), and from 280,131 to 280,417 on rich. The cause is that the arena of the engine holds the cells of the stored paths and no cells of the build.
- The fork pin moves to `c8e54f0`, with two fork changes that speed up an index and keep its output. The shadow check of the stitcher decides both directions in one pass and `can_be_shadowed` allocates less (`349fb5d`). The `replace` function of the vendored `tree-sitter-graph` keeps each compiled regular expression in a cache of the thread (`c8e54f0`). Before, the Python rules compiled the pattern on each call: 7608 compiles with 21 distinct patterns on ASTitch. On ASTitch (59 files, cold) the user-space instructions fall from 152.06 to 133.86 billion (-12.0 percent) and the user CPU time from about 21.0 s to 17.9 s. On agentman (62 files) the instructions fall from 101.77 to 87.69 billion (-13.8 percent). The `index.scip` files have the same SHA-256 as before and the `references` block of `--json`, `search_work` included, is equal.
- The fork pin moves to `27e2435`, with three fork changes: a vendored `tree-sitter-graph` whose syntax node id has the width of `usize` (this fixes a flaky "Duplicate variable" failure under load), `collections.abc` stubs with `isinstance` narrowing through a name that holds a tuple of classes, and a class member fan-out that only includes a method that can store an attribute of its first parameter. The Python pack sets the new stitcher option `max_scope_depth` to 1 in the resolve step (new field `BindingRules::max_scope_depth`; the TypeScript pack sets none). Against the pin `930f3e2`, in one paired run at 8 jobs: rich raw recall 96.80% to 96.82%, mypy 94.24% unchanged, stdlib 97.72% to 97.73%. Precision is unchanged on rich and stdlib, and falls from 95.60% to 95.56% on mypy. Wrong targets are unchanged (0, 0, 131). Bounded references on the standard library fall from 26 to 8 (the depth cap alone ends 2 of the 10 that remain without it as not targetable, and it changes no output). The wall time falls from 290 s to 168 s on mypy and from 170 s to 120 s on the standard library. On mypy, 2 locations go from resolved to unresolved (`semanal_newtype.py:139`, `semanal_typeddict.py:492`); scip-python agrees with neither answer.
- The fork pin moves to `930f3e2`. The fork narrows more `isinstance` guards, follows the return annotation of a string that holds one plain name, and keeps one more similar path at an attribute store. This restores most members that the pin `3240d66` lost. On mypy, the raw recall rises from 94.19% to 94.24%, and 21 of the 27 locations that `3240d66` lost resolve again. On rich, the raw recall rises from 96.78% to 96.80%, and the bounded references fall from 4 to 0. There are no wrong targets. On mypy, 3 locations go from resolved to ambiguous.
- The message of the `repaired-syntax` diagnostic says that a name in blanked text gets no occurrence.

- The fork pin moves to `3240d66`. The fork contracts the graph of each file, and a call of an annotated function follows the return annotation only. On mypy, the bounded references fall from 330 to 0, the raw recall rises from 94.11% to 94.19%, the wall time falls from 1,515 s to 533 s, and the peak memory falls from 5.45 GB to 4.22 GB. There are no wrong targets.
- `metalayer show` no longer prints `parent`; facts schema 10.
- `scippy metalayer check` takes `--project-root`. The old `--root` stays as a hidden alias.
- Metalayer facts schema version 9: the unused `root_id` column is gone. Older facts databases rebuild on open.

### Fixed

- A lambda parameter is a local symbol of its own, not the parameter symbol of the enclosing function (item 32).

## [0.1.0] - 2026-11-16

### Added

- `scippy index` writes a SCIP index of a project, with deterministic output and atomic writes.
- Python pack: definitions, imports, references, builtins and stubs as external symbols, and override relationships.
- Python resolution with the Stack Graphs fork: cross-file names, packages, aliases, `isinstance` narrowing, class keyword arguments, container element types, and `Optional[...]` annotations.
- Loci Markdown pack: notes, headings, blocks, links, and embeds, with the same states as `loci-core`.
- Loci roots, `roots_file`, and the ignore list: one index over notes and code repositories.
- TypeScript pack as a calibration guard. It is not supported.
- Parallel shards with `--jobs` and `--memory-budget`.
- Graph cache of file graphs, on by default.
- Experimental metalayer (SQLite): facts of each run, with a status for each file.
- `scippy metalayer` commands: `show`, `files`, `relations`, `edges`, `explain`, and `check`, with a versioned JSON envelope.
- Experimental identity store: entity IDs rebound across runs (tiers T1 to T5 for code, M2 to M5 for notes).
- `scippy metalayer entity` and `annotate` commands: `add`, `list`, `rm`, `status`, `accept`, and `reject`.
- `scippy index --json` and `--strict`.
- `scippy index` exit codes: 0 complete, 3 finished but incomplete, 1 failure, 2 usage.
- Accuracy oracle against `scip-python` (`scripts/oracle`).
- Testee gate and the `opt:slow` task for slow tests.
- Gate 6 conformance tests: core language names, invalid rules, a mixed run, creation order, and Loci CRLF notes.
- Oracle rerun for v0.1: Python on mypy and rich, Loci on the real vault.

### Changed

- The graph cache is on by default in the CLI.
- The default memory budget is a flat 50 GiB.
- The builtins and stubs graphs are built at build time and loaded in each run.
- The pipeline and the metalayer publish code are split into named modules and phases.
- `scippy index` is one entry point with an `IndexMode` value.
- The tests run with the `gate` profile.
- Identity tier T3 needs an equal body digest for a top-level class. Two classes with the same name no longer bind as moved.
- `scippy --version` prints `scippy 0.1.0`.

### Known limits

- The metalayer and the identity store are experimental. Entity IDs and the schema can change.
- Lambda parameters share the parameter symbol of their enclosing function (fork item 32).
- A whole-string annotation such as `"Optional[Foo]"` is not followed.
- The identity evaluation measured Python at scale only. Other languages have few cases.
- The tests cover Linux x86_64 only.
- The Loci comparison with `loci-core` was not rerun after the note, heading, and block change.
