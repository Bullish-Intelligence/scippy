# Scippy design

This target design comes from the architecture study of `a1a800a` and incorporates
the Python engine changes through `d0cd21f`. The steps from the shipped engine
to this design are in
[plan.md](plan.md). The evidence behind each choice is in the last section, and
the spike sources are in [spikes/](spikes/README.md).

Output formats, store schemas, flags, crate names and symbol strings may all
change. Changes to the facts consumed by `ast-summary` include a verified
consumer transition. Annotations live in the identity store,
which no rebuild of the facts touches.

## 1. Concept

Scippy turns a folder of files in any language into one loss-accounted fact set
of definitions, references and links, through data packs and a single resolver.
Everything else is a projection of that fact set.

The yardstick for every design choice is the cost of adding a language or a
file type.

### Core nouns

| Noun | Meaning |
| --- | --- |
| Project | A root folder plus optional extra roots. It is the input set. Every file that was not read in full is recorded as a loss. |
| Pack | A data folder that teaches Scippy one file type: a manifest, tree-sitter queries, and the name of its grammar. It turns one file into file facts. |
| File facts | The unresolved facts of one file: scopes, definitions, references, expressions and edges. They are a pure function of the pack and the file content. |
| Kernel | The one resolver. It reads the file facts of all packs and gives every reference exactly one outcome. |
| Fact set | The canonical typed result of a run: files with status, entities, definition sites, references with outcomes, and relations. |
| Entity | A named thing with a structural key that is stable across runs. Annotations attach to entities. |
| Projection | Anything derived from the fact set: the store, the SCIP export, a report. |

### Outside the concept

Stack Graphs, Loci and vault semantics, `loci-core` parity, agreement with
`scip-python` as a requirement (it stays as a measurement), graph caches, and
milestone gate numbers.

### Vocabulary rules

One name for one thing. The words below had several meanings and now have one.

| Word | The one meaning | Former other meanings, now renamed or gone |
| --- | --- | --- |
| kernel | the resolver | "engine" in five senses |
| pack | the data folder | the Rust `LanguagePack` trait |
| entity key | the structural identity of an entity | "identity" as SCIP symbol assignment |
| bind | match an entity of this run to an entity of an earlier run | "rebind" as Python name rebinding |
| root | a folder of the project | shard, import root, root set |
| store | the SQLite projection | "metalayer", which stays as the name of the command group |
| edge | a typed link between two entities at one place | "relation", which is now the sum of the references of a file to one symbol |

## 2. Shape

```
 files ──► pack (grammar + queries) ──► file facts ─┐
 files ──► pack ─────────────────────► file facts ─┼─► kernel ──► fact set ──► store (facts, identity)
 files ──► hand-written producer ────► file facts ─┘                      ├──► SCIP export
                                                                          └──► report
```

Three properties hold everywhere:

1. **Per-file facts are pure.** They depend on the pack digest, the path and the
   content digest, and hold no cross-file id. This is what makes a later cache
   or incremental index a local change.
2. **One resolver.** No pack resolves its own references. Links between file
   types (a note that names a code file, a document that names a symbol) need no
   special case, and determinism lives in one place.
3. **Honest outcomes.** Every reference has exactly one outcome: resolved,
   ambiguous with candidates, or unresolved with a reason. A limit or a cycle is
   reported as a reason. Nothing is dropped silently.

## 3. Packs

### Format

A pack is a directory. It needs no Rust crate.

```
packs/python/
  pack.toml
  declarations.scm  # definitions and plain references
  scopes.scm        # scopes, bindings, imports, exports
  match.scm         # the names that a `match` pattern binds
  types.scm         # members and light type flow
```

```toml
[pack]
id = "python"
name = "Python"
grammar = "python"         # a name in the list of compiled-in grammars
extensions = [".py"]
queries = ["declarations.scm", "match.scm", "scopes.scm", "types.scm"]

[paths]
separator = "."
templates = ["{path}.py", "{path}/__init__.py"]
package_file = "__init__.py"
steps = ["external", "roots", "package-parent"]

[symbols]                  # what differs between languages in the names of symbols
manager = "python"
module = "package"         # the package file stands for its folder
global_parameters = true   # a call in another file can name a parameter
rebinding = true           # a name bound twice in one place is one entity

[symbols.project]
manifest = "pyproject.toml"
name = ["project.name", "tool.poetry.name"]
version = ["project.version", "tool.poetry.version"]

[types]
constructor = "__init__"
class_order = "c3"
```

The rules for symbols that hold for every language are code, once, in
`crates/scippy-core/src/data_pack.rs`: a type is a type descriptor, a function in a type is a
method, and a name inside a function is local to its file.

The whole folder is embedded or read from disk as one unit. The list of query
files exists once, in `pack.toml`.

### Precision tiers

A tier says how far a pack resolves. The pack does not declare it: it follows from
the queries and tables of the pack. Past them, a reference gets an honest unresolved
reason such as `needs-types`.

| Tier | What resolves | What a pack author writes |
| --- | --- | --- |
| 0 | Syntactic definitions and links. No resolution across scopes. | `tags.scm`. Upstream grammar repositories ship one for many languages, in the shape Scippy uses. |
| 1 | References through lexical scopes and imports, across files. | Scopes, bindings, imports, exports, and the `[paths]` table. |
| 2 | Members through light type flow, class order, overrides. | Receivers, bases, annotations, type-flow expressions, and the `[types]` table. |

This makes "any language" breadth-first: a new language is useful at tier 0
within an hour and grows by tier.

### Query vocabulary

Capture names follow the upstream tree-sitter conventions, because they are the
only ones with a written specification and a Rust implementation:

- Tags: `@definition.<kind>`, `@name`, `@reference.<kind>`, `@doc`.
- Injections: `@injection.content`, `@injection.language`.
- Locals naming for scopes and bindings: `@local.scope`, `@local.definition`,
  `@local.reference`.

Scippy adds its own captures for what no ecosystem file covers. The full list is the table `FIXED`
in `crates/scippy-engine/src/capture.rs`. The main groups are:

- Scopes and flow: `@scope.inner`, `@choice` with `@choice.branch` and `@choice.default` (one
  of the blocks runs), `@rebinds` (a declaration that replaces the binding before it), `@maybe`
  (the block can be skipped), `@loop`, `@unbind`, and settings such as `scope.in-order`,
  `scope.deferred`, `scope.expression` and `definition.outward`.
- Imports: `@import`, `@import.module`, `@import.name`, `@import.item`, `@import.glob`, and the list
  of public names (`@exports.source`, `@exports.item`). An import with no `@import.name` and the
  setting `import.name "from-target"` takes the name of its target: the name of the unit that the
  path finds, or else the last segment of the path without its version (`paths.version_mark`).
- Units: `@unit.name`, alone in its pattern, is the name that a file gives its unit. It is no
  reference and no declaration.
- Types and members: `@reference.object`, `@reference.member`, `@type`, `@value`, `@returns`,
  `@base`, `@literal` with the setting `literal.class`, `@narrow.*`, and `@expr.<part>`.
- `@ignore` for what is no name. A capture never takes a comment: a match that would take one is
  no match, so a wildcard reaches the node that the pattern means.
- Members outside a type body: `@member-of` in a definition pattern is the name of the type that
  the declaration is a member of, though it stands outside the body. The name is a reference too,
  and it is read as a written type, so an alias names its type. When that names no one type, the
  declaration can be a member of any type of its unit: a member of its name is then certain only
  on a type that declares it itself. Its symbol has the written name as its scope.
- `definition.unnamed "true"`: a declaration with no name, such as a struct type that is written
  where it is used. `@name` is the word that opens it. It is in no list and has no symbol of its
  own, and a written type at its place is the class itself.
- A class with a written type, such as a name for a list of another type, is read as that type by
  an index and a loop. It also has what the body of that type declares, and its bases, but not
  what is declared outside that body.
- `definition.bases "merged"`: the members of the bases are at the depth of the class itself, as
  for an interface that embeds interfaces.
- `@expr.builtin` in a `@expr.*` pattern names the called function. The pattern states the value
  only when nothing but the built-ins binds the name. Otherwise the expression is a call of what
  the name means.
- `types.base_members`: by the name of a base outside the project, the members that it has. It can
  declare no other name, so a lookup of another name goes on past it. A base with none is left
  out of the class order.
- `pack.skip_dirs` names folders, and `pack.skip_prefixes` the first characters of file and folder
  names, that are no part of the project for the pack.
- `definition.also-reference "true"`: the name of the declaration is a reference too, read by the
  other patterns, such as a field that names its type. Such a pack keeps types and fields in
  separate namespaces, or the reference finds the declaration itself.
- `definition.redeclares "true"`: when the scope already has an earlier binding of the name, the
  pattern declares nothing and the name is a reference.
- `definition.element "by-position"`: the name is the element of the value at its place among the
  named siblings in its list. A name that is alone takes the whole value.
- `@reference.field` with `@reference.of`: a field of the written type at `of`, such as a key in a
  literal. Only a field counts. When that type surely has no such field, the name is a plain
  name. A literal that elides its type can give a node without a written type as `of`, and then the
  key has no target.
- `@expr.index` with the setting `expr.class` (no `@expr.head`): a written container type with no
  name; `[types.iterate]`, `[types.index]`, `types.tuples` and `[types.call]` read the class. A call
  of such a type gives a value of it, so it covers conversions and literals. A list of one type
  in a class of `types.tuples`, such as one result in parentheses, is that type.
- `types.capitalized_exports`: only the names that start with an uppercase letter leave their
  module. A key of another name in a literal of a type outside the project is a plain name, and a
  star import brings no other name.
- `@expr.cast` with `@expr.head`: a value of the written type at the head, such as a type assertion.
  A conversion to the name of a function is a call of it, because a grammar can read `f[A, B](x)`
  as a conversion. A class or a function that is indexed and called, `f[A](x)`, is the callee.
- `@expr.element` and `@expr.key` with `@expr.head`: a part of the container that the head writes,
  which does not write its type, such as a value or a key in a literal. It has the type that an
  index of the container yields, or the type that a loop over it yields first.
- `@reference.label`: the name of a label. A declaration with `definition.namespace "label"` is
  one, and only such a reference finds it.
- A call of a value of a class that is declared as a container of `[types.call]`, such as a name
  for a function type, is a call of the container.
- `[types.call]`: by container, the arguments that a call of a value of it yields.
- `class_order = "breadth"`: the bases level by level. A member at the smallest depth wins, several
  at one depth are all candidates, and a base outside the project at a depth with no member of the
  project can hold one.

Which declarations are local symbols of their file: parameters and names with a visible range of
their own. In a pack without `symbols.rebinding` also every declaration in or below a scope with
`scope.hides-locals` (a function body) or `scope.deferred` (a closure). The declarations of one
name, scope and namespace there are one local symbol.

### Units, manifests and module paths

`[unit]` makes several files share their top-level names. Without it each file is its own unit.

```toml
[unit]
of = "folder"                      # the files of a folder with one unit name are one unit
not_imported = ["main", "*_test"]  # units that no import can target
```

An import of a folder means its importable unit: of the allowed units, the one with most files,
then the first.

A unit is one module in the facts, with the unit name as its display name. Each of its files has a
module site, named at the place that gives the unit name. A declaration of one name in two files of
a unit, such as two files that a build chooses between, is one entity with two sites. When their
contents differ, its digests combine them, whatever the names of the files, so a change in any of
them is seen. A file that gives no unit name, such as an empty one, never makes its unit the main
one of a folder that has a named unit. A unit that is not the main one of its folder has a second
namespace, its unit name, so its symbols are never those of the main unit. Two folders can have one
module path, such as copies of a module: each of them has a second namespace `./<folder>` (`./.`
for the root), so a symbol never passes from one folder to another. So two units never declare one
symbol. Should two still do so, the run goes on with one entity and the warning `symbol-shared`.

A declaration with `@member-of` has the scopes of its type and the type before its own name, in
whatever file of the unit the type stands, and so has every declaration inside it. When the name
names no one type, the written name is the scope, as for a type, so such members stay apart and
keep their symbol when the type comes back. The name of the type at the declaration is no part of
its signature digest, so a rename of the type keeps its annotations. A link `file#Type.method`
finds it.

The identity store keeps the module of a unit and a shared declaration at the path of the first
file. A declaration that the old file still declares did not move. The module of a unit has the
unit name as its content, so its annotation does not pass to another unit that gets its symbol, and
waits for review when one file leaves the unit. An address that an entity had before does not take
a declaration from the entity that stands in the folder of that declaration.

```toml
[paths]
separator = "/"
templates = []                     # a path names a folder; needs [unit]
version_mark = "v"                 # `a/b/v2` and `a/b.v2` give the name `b`

[[paths.manifests]]
file = "go.mod"
grammar = "gomod"                  # without grammar and query the manifest is TOML
query = "manifest.scm"             # not listed in pack.queries
prefix = "module"                  # key of the start of the module paths of this folder
requirements = { list = "require", name = "name", version = "version" }

[symbols]
module = "folder"                  # one namespace: the whole module path of the folder
```

A manifest is one document of keys and values, and every key path reads it. In a manifest query a
capture `@module` writes the key `module`; the captures with a dot of one match, such as
`@require.name` and `@require.version`, write one table of the list `require`.

A module path that equals a prefix, or continues it at a separator, names a folder or a file below
that manifest and nothing else; the longest prefix counts. A folder below another prefix has other
paths. A prefix of a manifest in the project wins over a requirement, so that a repository of
several modules resolves to its own code. When a manifest with a prefix does not parse, a path
that nothing below its folder finds has no target. `requirements` gives an outside path the package name and version of the longest
requirement of the nearest manifest above the file.

Rules:

- An unknown capture name is a load error.
- `(#adjacent? @a @b)` is the one predicate of the engine: only whitespace stands between the two
  captures. An anchor of a query skips punctuation without a word, and this predicate does not.
- An unknown predicate or directive is a load error. Today the query wrapper
  ignores predicates it does not know, so such a pattern would match too much.
- Existing `locals.scm` files of editors are not a base. They are written for
  highlighting, are unmaintained in nvim-treesitter, and have scoping errors
  that only show when references are resolved.

### Grammars

- The first version compiles grammars in, behind a registry that maps a name to
  a grammar. Adding a built-in grammar is one dependency and one registry line.
- The tree-sitter runtime is the newest release (0.27 at the time of writing,
  which accepts grammar ABI 13 to 15).
- A grammar loaded at run time from WebAssembly stays an open door behind a
  cargo feature. It works, external scanners included, but it costs too much for
  the first version (see the evidence section). Native shared libraries loaded
  with `dlopen` are ruled out: unsandboxed code, and a C compiler or per-platform
  binaries on every machine.
- To keep that door open, six things hold in the grammar abstraction now:
  1. Loading a grammar is fallible and returns a rich error (pack, grammar,
     source, ABI, accepted range).
  2. Parsers are made only inside the syntax module.
  3. The registry owns process-wide state, not each grammar.
  4. The grammar's native type never appears outside the grammar constructor.
  5. A pack names its grammar by text, so it can name more than one for layers.
  6. Packs are read as data from a directory.

### Layers and several packs

- **Layers** serve grammars that jointly define one file type: Markdown block,
  Markdown inline and YAML front matter, or Python inside a quoted annotation.
  Each layer is parsed with included ranges, so spans stay in file coordinates.
  All layers of a file feed one file-facts value. The kernel never sees layers.
- **Several packs over one inventory.** One pack claims each file; an overlap is
  a load error. The pack of the referring file decides how to look up; the facts
  of the target file answer.
- **Foreign islands** such as code fences are opaque in the first version. Later
  they become virtual files owned by the other pack. Two packs' facts never
  share one file-facts value.

### The one hook

A grammar can carry a repair, `Grammar::with_repair`: a pure function from a text that the grammar
rejects to a text of the same length that it parses. Python uses it for syntax that is newer than its
grammar. The hook sees only text. It never sees facts or the resolver, and that rule is what keeps
resolution deterministic and in one place. Everything else about a language is data. When a language
needs more, extend the data format with something that holds for several languages.

A hand-written producer is the other escape hatch: Rust code that returns file
facts for a file type that tree-sitter queries cannot describe. It still does
not resolve anything.

## 4. Kernel

The kernel keeps the present resolver's formulation: demand-driven lookup over
an implicit scope graph, with name lookup, member lookup, class order and a
light type layer that call each other. A rewrite as stack graphs or as a
constraint solver would need the same mutual recursion and would have to
re-express the positional binding rules.

### Primitives

```rust
pub struct Ns(u8);                 // index into the pack's [namespaces]
pub struct NsSet(u32);

pub struct Scope { /* flags */ open: Option<Reason>, members_of: Option<Span> }

pub struct Def {
    name: String,
    key: Box<str>,                 // fold(ns, name); the index is keyed by it
    ns: NsSet,
    exported: bool,
    nameable: bool,
    /* name span, extent, scope, reach, binding */
}

pub enum Lookup {                  // closed; one per reference
    Lexical,                       // scope chain, then import-all edges, then the pack's open list
    Member { object: Option<Span>, whole: Span },
    Parameter { callee: Span },
    Binding(LocalDef),             // follow an import
    Path(PathRef),                 // cascade to a file, then an anchor in it
}
pub struct Ref { span: Span, ns: NsSet, lookup: Lookup }

pub enum Container { File(FileId), Type(DefId), Params(DefId) }
pub enum Found { Sites(Vec<DefId>), Module(FileId), Missing, Open(Reason), Limit(Reason) }

pub struct PathRef { text: String, anchor: Option<Anchor> }
pub enum Anchor { Item(Vec<Span>), Line(u32) }
pub struct Step { base: Base, templates: Vec<Template>, fold: Option<FoldId> }
pub enum Base {
    ExternalList, Roots, PackageParent,
    Project, FileDir,              // exact and relative paths
    Index(IndexId),                // stem, basename, or an indexed namespace such as alias
    Hook,
}
pub enum Located { File(FileId), Ambiguous(Vec<FileId>), External, Missing }
```

Four generalisations carry every language and file type studied so far:

1. **Namespaces.** A definition and a reference carry a namespace set, and the
   entity key includes it. A type and a value may share a name.
2. **One container lookup.** `lookup_in(container, ns, key)` over a file, a type
   or a parameter list replaces three near-copies. A scope may be *open* ("it
   may hold more than we can see"), which replaces three special reasons.
   Extension scopes (`members-of`) serve impl blocks.
3. **The path cascade as data.** Ordered steps of base, template, index and
   fold. The first step with a hit decides; more than one hit is ambiguous.
   This covers Python imports, relative paths, `crate::` prefixes, and note
   links by path, stem, alias or basename with case folding.
4. **Layers and several packs**, as described above.

Notes are a client of this kernel. `[[path/file#Heading]]` has the same shape as
`from path.file import Heading`: a path cascade to a file, then a member of that
file. Headings are section definitions in nested scopes, aliases are definitions
in an indexed namespace, and tags are open symbols with no declaration.

### The store of answers

Every memoised answer goes through one cycle-aware store.

- A completed answer is a pure function of its key over immutable file facts.
  Query order and the remaining evaluation budget are outside the key.
- Queries that need each other form a cycle. Their answers come from rounds. Each
  starts with nothing, and in each round it reads what the others held in the
  round before. So the answer depends on the query, and never on the question
  that came first. A type only grows from round to round. This preserves the
  shipped result for rebinding such as `retry = retry.increment(...)`. Inputs that
  are unknown outside the cycle stay unknown.
- An answer is final when no answer of its cycle changes any more. The answers of
  a round are never read as final ones.
- The limits count the longest chain of answers and the total work. A cycle is one
  step of a chain, and all its members have one cost. An answer that needs more is
  `too-deep` for every question.
- The names at the top level of modules are no queries. Imports make a graph of
  them, and a search finds the names of each import cycle together in linear time
  (`names.rs`). An import inside the cycle adds nothing. The answer is what the
  cycle finds outside itself, or `cyclic`.

### What stays Rust

Class linearisation, binding-order rules, the type layer, and path resolution
beyond templates (through the hook). These are algorithms, and they exist once.

### Determinism

Files are visited by path, references in source order, candidates sorted by
path and span. No hash-map order reaches the output.

## 5. Fact set

The fact set is the one canonical result. The store, the SCIP export and
identity binding are each a pure projection of it.

```rust
pub struct Snapshot {
    pub run: RunInfo,                 // tool version, project root, options, manifests
    pub files: Vec<FileFacts>,        // one per accepted file, lost ones included
    pub entities: Vec<Entity>,
    pub outside: Vec<OutsideEntity>,  // builtins, external modules, tags
    pub edges: Vec<Edge>,
    pub losses: Vec<InputLoss>,
    pub diagnostics: Vec<AnalysisDiagnostic>,
}
pub enum FileStatus { Indexed, Lost(LossReason) }

pub struct Entity {
    pub key: EntityKey,               // the structure of the name, stable across runs
    pub kind: Kind,                   // closed base kind plus an open label
    pub name: String,
    pub symbol: String,               // the SCIP symbol; the durable key comes from it
    pub file: FileIx,
    pub declaration: Option<Declaration>, // container names, parent, outline of a note
    pub container: Option<EntityId>,
    pub digests: Option<Digests>,     // signature, body, body tokens
    pub family: Code,                 // open: "code", "notes"; picks the bind rules
}
pub struct EntityKey {
    pub origin: EntityOriginKey,
    pub parents: Vec<KeyPart>,
    pub own: KeyPart,
}
pub struct KeyPart { pub ns: Code, pub name: String, pub discriminator: Option<String> }

// In FileFacts, in source order.
pub struct Site {
    pub entity: EntityId,
    pub kind: DeclKind,
    pub name: Span,
    pub extent: Span,
    pub body: Option<Span>,
    pub container: Option<u32>,       // the site of the file that holds this one
}
pub struct Reference {
    pub span: Span,
    pub usage: ReferenceUse,          // Definition | Embed | Import | Link | Use
    pub kind: Option<ReferenceKind>,  // plain, member, or keyword name
    pub outcome: Outcome<Target>,
}
pub enum Outcome<T> {
    Resolved { target: T },
    Ambiguous { candidates: Candidates<T>, kind: AmbiguityKind, unordered: bool },
    Unresolved { reason: String },
}
pub enum Target { Entity(EntityId), Outside(OutsideId) }

pub struct Edge {
    pub kind: EdgeKind,               // Embed | Import | Inheritance | Link | Override
    pub file: FileIx,
    pub span: Option<Span>,
    pub from: Option<Target>,         // none for an edge of the file itself
    pub to: Outcome<Target>,          // a link may be missing or ambiguous
    pub link: Option<Link>,           // link kind, label, state
}
pub struct Code(Arc<str>);            // a stable text that a pack supplies
```

Rules:

- A reference carries an entity id from the kernel to every projection. Nothing
  is flattened to a span and joined back.
- Closed, language-neutral: spans, paths, usages, the three outcomes, base kinds,
  loss reasons, the edge kinds.
- Open, supplied by a pack: unresolved reasons, kind labels, family, link kinds
  and states.
- The entity key comes from the stable unit origin and structural container
  path. Each path component carries a namespace and name, plus a structural
  discriminator where needed, such as an overload signature. Run-local IDs
  belong to the fact set and have no part in the persisted key.

## 6. Projections

### Store

One crate, two modules, two SQLite files:

- **Facts**: one published fact set and its revision. Each value of the fact set
  is a row with its JSON text. A reader loads the fact set and asks it
  (`query.rs`). A file with another format version is dropped and rebuilt.
- **Identity**: entities, locators, outcomes of binding, and annotations. It is
  durable. A file with another format version is refused and stays as it is.

There is one format of each file, and no code that reads an older one. A publish
holds the write lock of the facts, binds and commits the identity, and then commits
the facts. A stop at any point loses nothing: the next publish finds what is done.

Identity binding links entities from the current run to durable IDs. The durable
key is the SCIP symbol without the package version, and for notes the path or the
id with the headings.

- An exact key binds, also after an edit. The entity stays `matched`. It does not bind when
  the content belonged to another entity in the last run, or when the entity was lost before
  and the content is another one.
- When the content of an entity has a new place and other content is at its key, nobody can
  tell a rename from a copy with an edit. The annotation waits for review with both places.
- Content of less than 10 tokens is equal in many places. It counts only when two entities
  exchanged their contents, and that waits for review too.
- Else the tiers look for a move or a rename, by name and by content. A pair binds
  only when it is the only one and the content does not speak against it. It is
  then `moved`, until somebody accepts or rejects it.
- An equal name with other content, several candidates, and equal files with no
  content are no proof. The annotation stays on its durable ID for review, with
  the candidates.
- A rejected pair never binds again.

The tiers are a table of specifications (`identity/rebind/tiers.rs`).

### SCIP

SCIP is an export at the edge, in its own crate. There is one encoder, and it reads
the fact set and the texts of the files. It also makes the symbol string of an
entity, from the package and the descriptors that the pack gives. No other crate
depends on protobuf.

The same edge can later import: where a precise indexer already emits SCIP for a
language, its output can become a fact set, and identity and annotations work on
top. This is an open door, not a plan.

### Library hygiene

- No printing and no environment reads below the command line. An operation
  returns its timings and diagnostics beside its result. One optional progress
  callback serves live output.
- One configuration model, resolved once, each value remembering its source:
  explicit options, then `SCIPPY_*` environment, then a per-project
  `scippy.toml`, then a pack's suggestion, then defaults.
- The request holds the root, limits and a package override. It holds no cache or
  thread knobs.

## 7. Crates

| Crate | Purpose | May depend on |
| --- | --- | --- |
| `scippy` | The library: vocabulary and fact set, pack loader, grammar registry, kernel, discovery, pipeline, configuration, and the facade `Scippy::open(root).index()`. | tree-sitter, grammars as cargo features, serde |
| `scippy-store` | The facts and identity projections. | `scippy` (model module only), rusqlite |
| `scippy-scip` | SCIP export, later import. | `scippy`, scip, protobuf |
| `scippy-cli` | Flags, environment, printing. | the three above |
| `packs/*` | Data folders. | nothing |

In the four-crate layout, the store and SCIP depend on the model portion of
`scippy`. Use Cargo features to keep the model available without pulling in
tree-sitter for a standalone store build. Keep the existing model crate if
feature separation fails to preserve that dependency boundary. Protobuf
belongs at the SCIP edge, and printing belongs in the CLI.

## 8. Incremental indexing

Nothing is built now. Four properties are kept so that it can be added without
reshaping anything:

1. File facts are a pure function of pack digest, path and content digest.
2. Entity keys derive from content, never from a run-local index.
3. Linking runs per unit (root), and each unit carries a digest of its pack, its
   files and its dependencies.
4. The fact set nests facts by file.

A native module couples two units: the Python unit that reads it depends on the Rust unit and the
manifest that give it, so a change in either one makes both stale. Today each run reads everything, and
`metalayer check` reports a changed `.rs` file or manifest.

Not to build until a measurement asks for it: an on-disk fact cache, a resolve
memo across runs, sessions, memory-budget scheduling, or invalidation finer than
a unit.

## 9. Evidence

What was run, and what is judgment. Sources are in [spikes/](spikes/README.md).

### Measured

| Question | What ran | Result |
| --- | --- | --- |
| Does resolution depend on order today? | Six tests on the present resolver (`spikes/memo-order`). | Yes. The same reference resolves or reports `too-deep` depending on statement or file order, because answers cut short by a depth limit or an open cycle are stored. |
| Can a query store give order-independent answers? | A model kernel written twice, on salsa 0.29 and on a 46-line hand-written store (`spikes/cycle-store`). | Both give the same answers in every order tested, byte for byte, using the same cyclic fallback. The model leaves out ambiguous outcomes, nested scopes and union types. |
| Does a type cycle have useful evidence? | The shipped evaluator and its regression tests at `d0cd21f`. | Self-rebinding and mutually dependent names retain the types supplied by concrete sources. Cycles with no source supply no type, and a genuine unknown stays unknown. |
| Is salsa worth adopting now? | Same spike. | No. Its persistence panics on a project with a cycle; a query on a cycle without declared handling panics at run time; about 17 new crates; a 0.x API. Its real gain is incremental re-execution (1 of 1,874 queries after an unrelated edit), which nothing needs yet. |
| What does a new code language cost today? | A Rust-language pack on the present engine (`spikes/rust-pack`). | 52 lines of data and 20 lines of glue for the pack, no engine change; 139 more lines of Rust for the adapter. Rust `let` shadowing and `crate::` paths did not fit. |
| Can existing editor queries be the base tier? | Counted nvim-treesitter (323 languages), Helix (341) and 11 upstream grammar repositories; compiled and compared the Python files. | No for `locals.scm` (about 20 to 30 percent saved, the easy lines, with scoping errors). Yes for `tags.scm` at tier 0 and `injections.scm`. |
| Can a pack be pure data with a grammar loaded at run time? | CPython's `Lib/` (1,735 files, 33 MB) parsed with a compiled-in grammar, a `dlopen` library and a downloaded WebAssembly grammar on tree-sitter 0.27.3 (`spikes/runtime-grammars`). | Yes, with identical trees and matches, external scanners and included ranges working. Cost of WebAssembly against compiled-in: 96 crates against 15, 18.9 MB binary against 4.66 MB, 1,063 s clean build against 146 s plus cmake, parsing 1.6 to 2.4 times slower, 80 to 340 ms to load each grammar. |
| Do current grammars work? | Same spike. | tree-sitter 0.27.3 accepts ABI 13 to 15. The Python pack queries written for grammar 0.23.5 compile unchanged against 0.25.0. Markdown block, inline and YAML front matter parse as layers. |

### Read from the code, not run

- The present pack contract is spread over seven traits, and an entity that the
  resolver found is flattened to a span, joined back by span, and can be refused
  afterwards.
- The Stack Graphs path is between 5.7k and 11.5k lines of the core, depending
  on how shared files are counted, plus four fork crates and a 13.8 MB prebuilt
  blob.
- Class linearisation and body digests each exist twice.
- The notes folder that the owner wants indexed has about 4,600 Markdown files,
  about 3,050 wikilinks mostly of the form `[[path/file.md|Label]]`, about 530
  notes with an existing id in front matter, and about 770 links to absolute
  code paths with line numbers.

### Still untested

- Whether note links fit the path cascade with no kernel branch on pack
  identity. If the Markdown grammar cannot give reliable link spans, use a
  hand-written producer to extract the same unresolved file facts. If the
  lookup semantics themselves fail to fit, revisit the shared lookup model
  using the step 5 fixture.
- Whether the kernel generalisations hold for a second language. The design is
  abandoned in favour of explicit scope edges as data if a TypeScript-like pack
  needs more than about 300 lines of new kernel Rust after the path cascade, or
  if a hook starts to need facts or the resolver.
- Wikilink and tag support in the Markdown grammar are build-time extensions
  that nobody has checked.
- Speed and memory of the kernel on a large project.
