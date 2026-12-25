# Build plan

Written 2026-12-25. It leads from trunk to the target in [design.md](design.md).
There are no backward-compatibility constraints: output, schemas, flags, crate
names and symbol strings may change at any step.

Rules for every step:

- One lane per sub-step, landed in order. Each landed state builds, passes its
  gate, and indexes Python.
- Test by what changed: by crate and by test name while editing, one full gate
  for each landed stack.
- A step that only deletes or moves code proves itself by identical output on
  the reference inputs (see step 1), not by new tests.
- When a deletion would force a reshaping that belongs to a later step, leave
  the smallest shim and list it in "Shims left behind" at the end of this file.
- Update this file when a step lands: tick it, and record what was learned.

## Overview

| Step | What | Depends on | Changes output |
| --- | --- | --- | --- |
| 1 | Baseline: record the commit, the reference outputs and the scores; settle the licence | nothing | no |
| 2 | Delete the Stack Graphs path, the fork, the TypeScript and Loci packs and the dual contract; move to the newest tree-sitter | 1 | flags and packs go; Python output must not change before 2d |
| 3 | Kernel on the cycle-aware store; file facts as the pack contract | 2 | yes: `too-deep` reasons go, `cyclic` appears |
| 4 | Fact set canonical with structural entity keys; store and SCIP export as projections | 3 | yes: store schema, symbol derivation |
| 5 | Kernel generalisation: namespaces, container lookup, path cascade, layers, several packs; pack as a pure data folder | 3 | no for Python |
| 6 | Packs: Python at tier 2, notes at tier 1, a third language to measure the cost | 4, 5 | new packs |
| 7 | Measure: oracle scores and speed | 6 | no |

Steps 4 and 5 are independent of each other and may run in parallel lanes once
step 3 has landed.

## Step 1: baseline

Purpose: be able to say, after every later step, what changed and whether it was
meant to.

1. **Close the open work.** Land or close every open lane first (`projectman
   lanes`). Engine-side fixes to Python precision are worth landing. Work on the
   Stack Graphs path or on the adapter between the two paths is not; step 2
   deletes it.
2. **Record the baseline commit** here, by hash. Ask the owner whether a tag is
   wanted; projectman has no tag command.

   Baseline commit: _to fill in_

3. **Reference outputs.** With the new engine (`--engine scippy`), index a fixed
   set of inputs and store, outside the repository, the SCIP file and the
   `--json` report of each, with a SHA-256 list:
   - every Python fixture project under `languages/python/tests/fixtures` and
     `crates/scippy-cli/tests/fixtures` that the new engine can index;
   - the `rich` corpus of the oracle, if the corpora are present or can be
     fetched (`scripts/oracle/fetch_corpora.sh`).

   Write a small script that produces this set from a given binary, so that any
   later commit can be compared with one command. Keep the script in `scripts/`.
4. **Scores.** `scripts/oracle/RESULTS.md` holds the last scores of the Stack
   Graphs path (run `merge5-f051ca6`, 2026-11-23). Keep that file. Give the
   oracle scripts an engine option and score the new engine once on as many of
   the six corpora as the machine allows, starting with `rich`. Record the
   numbers in `RESULTS.md` under a new heading. This is the only step where both
   paths exist, so also record how the two differ on `rich`, reference by
   reference, as counts by category.
5. **Licence.** The repository declares none: no `LICENSE` file, no `license`
   key in any `Cargo.toml`. The owner decides. Until then, vendor no query file
   from another project. (Upstream grammar `tags.scm` files are MIT, Helix
   queries are MPL-2.0 per file, nvim-treesitter is Apache-2.0.)

Done when: the hash is recorded, the comparison script exists and has produced
the reference set, the new engine has at least one recorded score, and the
licence question has an answer or is recorded as open with the owner.

## Step 2: delete

Purpose: one resolver, one contract, current grammars. No design work happens in
this step. Python results from the new engine must stay identical through 2a to
2c, proved with the comparison script of step 1.

### 2a. Make the Python pack stand alone

Today the new-engine Python pack leans on the Stack Graphs pack and on the fork
crate. Before anything is deleted:

- Move the data that it reads from `tree-sitter-stack-graphs-python` (the
  builtins stub source, the list of stub modules, the standard-library version)
  into the Python pack's own folder as data.
- Give it its own project model, manifest reading, syntax repair and symbol
  naming, by moving that code out of the Stack Graphs pack. Do not rewrite it.
- Remove the forwarding from the new pack to the old one.
- Embed the pack folder as a whole, so that the list of query files exists once.

Proof: identical reference outputs. The Python pack no longer names the fork
crate in `Cargo.toml`.

### 2b. One Python pack, no other packs

- Make the new engine the only Python path. Remove `--engine`, the engine choice
  in the registry, and the test that compares the two paths.
- Delete the Stack Graphs Python pack: its rules loader, its query file, its
  receiver module where the new pack has its own rule, and `build.rs` with the
  prebuilt blob.
- Delete `languages/typescript` with its tests and fixtures. TypeScript returns
  in step 6 as a data pack, if at all.
- Delete `languages/loci` with its tests, fixtures and golden files, the
  `scippy notes` command, `docs/notes-protocol.md` and `scripts/loci-oracle.sh`.
  Notes return in step 6 as a data pack that needs no vault file.
- Keep the note family in the identity code and its unit tests. Annotations on
  notes remain wanted. Delete only tests that need the Loci pack to produce
  their input.

Proof: identical reference outputs for Python. `scippy languages` lists Python
only.

### 2c. Delete the Stack Graphs path

- In the core: the binding engine, the resolve memo and its store, the graph
  cache, the shard pipeline and root reuse, the loader and its parallel and
  memory scheduling, the session, the extractor, and the Stack Graphs half of
  the pack contract (`Analysis`, `Engine::StackGraphs`, binding rules, dialects,
  support files, `resolver_globals`).
- The request fields and command-line flags that only that path reads: resolve
  and build threads, memory budget, graph cache, root reuse, resolve limits,
  memo, and the three work limits.
- The four fork dependencies, `controlled-option`, and `bincode`, `zstd` and
  the core's `rusqlite` if nothing else needs them.
- The `gate` profile override that exists to decode the prebuilt blob, and the
  environment switches `SCIPPY_RESOLVE_MEMO`, `SCIPPY_GRAPH_CACHE`.
- The tests that pin only that path: graph cache, root reuse, memo sessions,
  admission of the deleted limits.
- Code that both paths shared stays, even where it is shaped by Stack Graphs
  (the `Facts` struct, `reconcile`, the join by span). Steps 3 and 4 replace it.
  List each such piece under "Shims left behind".

Proof: identical reference outputs. `cargo tree` shows no `stack-graphs` crate.
Record the line counts and the clean build time before and after.

### 2d. Newest tree-sitter and grammars

- Remove the tree-sitter pin that existed for the fork. Move to the newest
  tree-sitter release and the newest `tree-sitter-python`.
- Known API change: `QueryMatch.captures` is a method.
- Make a grammar that the runtime rejects a clear load error that names the
  pack, the grammar and the accepted ABI range.
- Make an unknown predicate or directive in a query file a load error.

Proof: the engine tests pass. Reference outputs may differ where the grammar
changed a node shape; inspect every difference, fix the pack queries where the
old answer was right, and record what remains as intended.

### 2e. Say what the project is

- Replace the README with the concept of [design.md](design.md): what Scippy is,
  how to run it, where the design and the plan are. Move nothing else over; the
  Python resolution policy that fills most of the old README belongs with the
  Python pack and is rewritten when the pack is, in step 6.
- Delete `PORTFOLIO.md`, the Loci parts of `.siteman/content`, and every
  reference to documents that are not in the tree (`SCIPPY_ARCHITECTURE.md`,
  `METALAYER_*.md`, the ADRs).
- Add a CHANGELOG entry for the removal.
- Extend `.gitignore` so that no build output directory such as `target-base/`
  can be recorded.

Done when: 2a to 2e have landed, the full gate is green on the last one, and the
"Shims left behind" list is complete.

## Step 3: the kernel

- Replace the two memo tables, the depth arguments, the two limits and the
  `resolving` stack with the cycle-aware store of
  [spikes/cycle-store/hand.rs](spikes/cycle-store/hand.rs). Each query declares
  its cyclic answer.
- Run the kernel on a large-stack thread, with one reported error when the open
  stack grows past a bound.
- Bring over [spikes/memo-order/memo_order.rs](spikes/memo-order/memo_order.rs)
  as a permanent test: every case, in every order, one answer. Add orders that
  shuffle files.
- Make file facts the public contract between a pack and the kernel: a value
  that a hand-written producer can build without tree-sitter.
- Remove the Python-only code from the kernel's input side into the hook trait:
  requirement-name folding and parsing, TOML-only manifests (one value tree for
  TOML and JSON), text hacks (`rsplit('.')`, `super` by text, the forward
  reference parser).

Done when: no function in the kernel takes a depth; the order tests pass; the
`too-deep` reason is gone and `cyclic` is documented; a test builds file facts
by hand and resolves them.

## Step 4: the fact set

- Introduce the fact set of design section 5 as the result of a run. The kernel
  writes entity targets into it directly. Delete the flatten to spans, the join
  by span, the post-hoc refusal by a project model, and the second copies of
  class order and body digests.
- Entity keys are structural. Identity binding reads them from `Entity`; it no
  longer parses symbol text or maps kind names.
- The kernel emits inheritance and override relations and the kind of an
  ambiguity.
- Split out `scippy-scip`. Symbol strings are derived there from the entity key
  and the pack's `[symbols]` table, with the `name` hook for exceptions.
- The store depends on the model only, loses its Stack Graphs and Loci columns,
  and gets a new facts schema version. The identity store gets a migration or,
  if the owner agrees, a fresh start.
- Library hygiene: no printing or environment reads below the command line; one
  configuration model; the facade `Scippy::open(root).index()`.

Done when: the SCIP export and the store are each written against the fact set
alone; the crate graph is the one of design section 7.

## Step 5: generalise

In this order, each landable alone, Python outcomes unchanged:

1. Namespaces on definitions and references, the fold key in the index, the
   namespace in the entity key.
2. One container lookup with open scopes and an export policy.
3. The path cascade as data: project and file-relative bases, `..`, index steps,
   folding, ambiguous files, prefix rules.
4. Several packs over one inventory.
5. Layers with included ranges and `injections.scm`.
6. Sub-capture: a regular-expression split of one captured node into named
   spans; item and line anchors.
7. Extension scopes (`members-of`).
8. The pack as a pure data folder: grammar table, `[symbols]`, tiers, upstream
   capture names, the grammar registry with the six properties of design
   section 3.

Stop and reconsider if any abandonment condition of design section 9 is met.

## Step 6: packs

- **Python**, tier 2, as a data folder. Its resolution policy is documented with
  the pack.
- **Notes**, tier 1: any `.md` file, no configuration file. Wikilinks and embeds
  with heading and block anchors, Markdown links, front-matter tags and aliases,
  an external id from a configurable front-matter key (`id` by default, with the
  existing `loci.id` values read as well), ignore files honoured, query embeds
  such as `![[@pinned]]` not treated as links, absolute paths with a line number
  treated as references to code. Golden tests on a fixture shaped like the
  owner's notes folder.
- **A third language** at tier 1, chosen to stress what Python does not: two
  namespaces or explicit exports. Record every file and line it needed. That
  record is the measure of the design.

## Step 7: measure

- Score Python on the six oracle corpora and compare with step 1.
- Measure time and memory on the largest corpus. Only now decide whether
  anything of design section 8 is worth building.

## Shims left behind

_None yet. Step 2 fills this in._

## Log

- 2026-12-25: design and plan written. Trunk was `673a093`.
