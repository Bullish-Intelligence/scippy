# Build plan

This guide takes the shipped Python engine at `d0cd21f` to the target in
[design.md](design.md). Output formats, schemas, flags, crate names and symbol
strings may change. Coordinate changes that affect `ast-summary` with the
consumer, and migrate durable annotations when the identity schema changes.

## Start or resume in a new session

1. Read this guide and [design.md](design.md), then check [progress](#progress)
   for the last verified step. These files and the artifacts listed in progress
   carry the handoff. The exported study is optional background.
2. Run `git status --short --branch` and `git log -5 --oneline`. Resume the
   active lane recorded in progress or start from current trunk at the first
   pending step whose dependencies are complete. Use the pinned commit in
   step 1 to reproduce the baseline.
3. Build in [the repository's development environment](../devenv.nix).
   Run targeted tests during edits, such as
   `devenv shell -- cargo test -p scippy-engine --test engine type_cycles`
   against the baseline. Use the full repository gate once for each stack
   before landing, through Projectman lane verification or
   `devenv shell -- testee verify`.
4. Store comparison outputs in a persistent directory outside tracked files
   and record its path in progress. Follow
   [the oracle setup guide](../scripts/oracle/README.md) for pinned corpora and
   reference indexes. Start with tracked fixtures while preparing external
   inputs.
5. At each checkpoint, record the commit or lane, verification commands,
   artifact locations, and accepted differences. If interrupted, record the
   next unchecked item and any blocker so the next session can resume there.

## Working rules

- One lane per sub-step, landed in order. Each landed state builds, passes its
  gate, and indexes Python.
- Test by what changed: by crate and by test name while editing, one full gate
  for each landed stack.
- A step that only deletes or moves code proves itself by identical output on
  the reference inputs (see step 1), not by new tests.
- When a deletion would force a reshaping that belongs to a later step, leave
  the smallest shim and list it in "Shims left behind" at the end of this file.
- Update progress when a step lands and remove shims as their owning step
  replaces them.

## Overview

| Step | What | Depends on | Changes output |
| --- | --- | --- | --- |
| 1 | Freeze the comparison baseline, measure link coverage and verify `ast-summary` | nothing | no |
| 2 | Delete the Stack Graphs path, the fork, the TypeScript and Loci packs and the dual contract; move to the newest tree-sitter | 1 | flags and packs go; Python output must not change before 2d |
| 3 | Make file facts the pack contract and make memoization order independent while preserving type flow through cycles | 2 | yes, where cycle and limit handling changes an outcome |
| 4 | Produce the canonical fact set, verify durable keys and annotation rebinding, and migrate projections and the consumer | 3 | yes, for schemas and symbol derivation |
| 5 | Generalize the kernel and pack format alongside thin Markdown and Rust examples | 3 | no for Python |
| 6 | Finish the tier 2 Python and tier 1 Markdown and Rust packs | 4, 5 | new packs |
| 7 | Measure: oracle scores and speed | 6 | no |

Steps 4 and 5 may run in parallel after step 3 once they agree on the shared
namespace and entity-key representation.

## Step 1: baseline

Capture the behavior that later steps will compare against.

1. **Check active work.** Inspect lanes that touch the resolver, packs, or
   comparison scripts. Use the pinned revision for reference outputs and
   record any Python fixes on trunk that the cutover candidate must include.
2. **Build the baseline.** Use commit
   `d0cd21f5676b4db436b4a01a5a908d1b719c8074` in a separate checkout.
   From its root run
   `devenv shell -- cargo build --locked --release -p scippy-cli --bin scippy`.
   Use the binary from the configured Cargo target directory, normally
   `target/release/scippy`. Record its digest, tool versions, corpus
   revisions, and indexing options. Save the binary or its build recipe so
   both engines remain available after cutover.

3. **Reference outputs.** With the new engine (`--engine scippy`), index a fixed
   set of inputs and store, outside the repository, the SCIP file, `--json`
   report, and facts export of each, with a SHA-256 list:
   - every Python fixture project under `languages/python/tests/fixtures` and
     `crates/scippy-cli/tests/fixtures` that the new engine can index;
   - the `rich` corpus of the oracle, if the corpora are present or can be
     fetched (`scripts/oracle/fetch_corpora.sh`).

   Write a small script that produces this set from a given binary, so that any
   later commit can be compared with one command. Keep the script in `scripts/`.
   Write the facts database to a fresh location for each input and export it
   with `metalayer export --db PATH --json`. Record exit status and loss
   reports alongside the output so incomplete inputs remain visible.
   Compare SCIP bytes and compare report and export contents after removing
   only documented volatile metadata such as timings and scratch paths.
4. **Scores.** `scripts/oracle/RESULTS.md` holds the last scores of the Stack
   Graphs path (run `merge5-f051ca6`, 2026-11-23). Keep that file. Give the
   oracle scripts an engine option and score the new engine once on as many of
   the six corpora as the machine allows, starting with `rich`. Record the
   numbers in `RESULTS.md` under a new heading. Use the baseline build to
   compare both engines on `rich` and any available projects from the earlier
   comparison. Record the aggregate score with its denominator and the files
   covered by the reference tools. For
   each project and reference kind, report missing reference sites, changes
   between resolved, ambiguous and unresolved, and missing or extra targets
   at shared sites. Separate references the tools cannot judge from
   disagreements. Compare whole target sets as well as overlap so a matching
   member of a union cannot hide a missing or extra member.
5. **Run the consumer.** Pick a fixed Python input with cross-file references
   and record the baseline `ast-summary` plan from a fresh index. Use a
   disposable source copy and a fresh scratch directory for each run.

   ```sh
   XDG_STATE_HOME="$scratch/state" XDG_CACHE_HOME="$scratch/xdg-cache" \
     ast-summary run "$fixture_root" --dry-run --scippy "$candidate_scippy" \
     --name scippy-cutover \
     --cache "$scratch/cache" --output "$scratch/output"
   ```

   On the baseline, pass a wrapper as `candidate_scippy` that adds
   `--engine scippy` only to `index`. Use the candidate binary directly once
   it is the sole engine. Check that the consumer builds and reads the new
   index and produces the expected summary units. Save the exported definition
   extents, reference targets, and loss/completeness fields used by the
   consumer. Keep the same fixture for the cutover and for step 4.
6. **Licence.** Record the owner's decision or leave it open as described
   under [open decisions](#open-decisions).

Done when the comparison script has produced the reference set, the new engine
has at least one recorded score and a link-difference report, the consumer
smoke check passes with the new engine, and the licence question has an answer
or is recorded as open with the owner.

## Step 2: delete

Purpose: one resolver, one contract, current grammars. No design work happens in
this step. Python results from the new engine must stay identical through 2a to
2c, proved with the comparison script of step 1.

### 2a. Make the Python pack stand alone

Today the new-engine Python pack leans on the Stack Graphs pack and on the fork
crate. Start in [languages/python/src/scippy.rs](../languages/python/src/scippy.rs)
and follow its calls into [lib.rs](../languages/python/src/lib.rs), the manifest
and repair modules, and the [Python pack manifest](../languages/python/pack/pack.toml).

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

- Start in the [CLI registry](../crates/scippy-cli/src/registry.rs) and
  [CLI entry point](../crates/scippy-cli/src/main.rs).
- Make the new engine the only Python path. Remove `--engine`, the engine choice
  in the registry, and the test that compares the two paths.
- Delete the Stack Graphs Python pack: its rules loader, its query file, its
  receiver module where the new pack has its own rule, and `build.rs` with the
  prebuilt blob.
- Delete `languages/typescript` with its tests and fixtures. Rust is the
  replacement code-language pack in this plan.
- Delete `languages/loci` with its tests, fixtures and golden files, the
  `scippy notes` command, `docs/notes-protocol.md` and `scripts/loci-oracle.sh`.
  Notes return in step 6 as a data pack that needs no vault file.
- Keep the note family in the identity code and its unit tests. Annotations on
  notes remain wanted. Delete only tests that need the Loci pack to produce
  their input.

Proof: identical reference outputs for Python. Run the step 1 consumer smoke
check on the cutover candidate before landing it. `scippy languages` lists
Python only.

### 2c. Delete the Stack Graphs path

- Start from [the pack contract](../crates/scippy-core/src/language.rs) and
  the legacy pipeline (`pipeline/stack.rs`, now deleted). Follow
  their call sites through the core, request and CLI.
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

- Replace the README with the concept of [design.md](design.md), instructions
  for running the library and CLI, and links to the design and plan. Describe
  the current language support. Move Python's resolution policy to the pack
  docs when the pack is finalized in step 6.
- Delete `PORTFOLIO.md`, the Loci parts of `.siteman/content`, and every
  reference to documents that are not in the tree.
- Add a CHANGELOG entry for the removal.
- Extend `.gitignore` so that no build output directory such as `target-base/`
  can be recorded.

Done when 2a to 2e have landed, the full gate is green on the last one, and the
"Shims left behind" list is complete.

## Step 3: the kernel

1. **Pin existing behavior.** Keep the [type cycle tests](../crates/scippy-engine/tests/it/engine.rs)
   for self-rebinding, mutually dependent names, unions with an unknown part,
   unseeded cycles, and reference order. Adapt
   [the memo order spike](spikes/memo-order/memo_order.rs) into permanent
   regressions. Shuffle file and query visitation and compare outcomes,
   including reasons and candidates. For source permutations, compare
   equivalent references without assuming their offsets stay the same.
2. **Refactor query evaluation.** Use
   [the hand-written memo spike](spikes/cycle-store/hand.rs) for the open and
   completed query bookkeeping. Base type-cycle handling on
   [the shipped type evaluator](../crates/scippy-engine/src/typing.rs).
   Iterate a type cycle from its known sources until no answer grows, keeping
   provisional results out of the completed cache until the cycle settles.
   Preserve genuinely unknown inputs. A pure alias cycle with no target can
   report a cycle, and an invalid inheritance cycle keeps its hierarchy
   failure. An evaluation stopped by a resource limit must report that limit
   and leave no reusable partial answer.
3. **Remove depth from query keys and calls.** Centralize resource limits at
   the evaluator boundary. Exercise deep acyclic chains and branching cycles
   on the intended stack budget before selecting it. Keep exact outcomes for
   inputs that finish and an explicit failure for inputs that exhaust the
   budget.
4. **Expose file facts.** Make immutable file facts the contract between packs
   and the kernel. Add a test that constructs them without tree-sitter and
   resolves a reference. Move manifest interpretation, requirement-name
   folding, and syntax repair to the input side. Represent forward annotation
   references and special expressions as facts so the kernel can evaluate them
   without reading their source syntax.

Done when query order can change without changing answers, existing Python
type-cycle regressions pass, handwritten facts use the same resolver as parsed
facts, and any differences from the step 1 corpus are explained.

## Step 4: the fact set

1. **Define the canonical result and keys.** Build on
   [the existing model](../crates/scippy-model/src/lib.rs) and use
   [the current result boundary](../crates/scippy-core/src/result.rs) to
   identify output callers. The fact set uses local entity IDs for links.
   Persisted keys use a stable unit origin, container path, namespace and a
   local name or structural discriminator. Build the same facts with different
   allocation orders and assert that their serialized keys agree.
2. **Return typed targets from the kernel.** Replace the span round trip in
   the native pipeline (`pipeline/native.rs`, now deleted) and the
   project model's post-hoc target refusal. Emit inheritance and override
   relations and the kind of an ambiguity. Remove duplicate class-order and
   digest calculations after all callers use the new facts.
3. **Move the projections.** Split out `scippy-scip` from the current
   SCIP emitter (`emit.rs`, now deleted). Derive symbol strings
   from entity keys and the pack's `[symbols]` table, with the `name` hook for
   exceptions. Switch
   [facts publishing](../crates/scippy-store/src/facts.rs) to the
   canonical result, remove legacy columns, and version the disposable
   facts schema. Check both projections before removing the old result paths.
   Inspect the standalone store dependency tree to verify the model boundary
   in design section 7.
4. **Prove rebinding.** Adapt
   [the existing identity scenarios](../crates/scippy-cli/tests/it/identity_scenarios.rs)
   before settling the schema. Attach annotations to the starting entities.
   Check that a code move and a note rename with an explicit ID retain the
   durable ID and annotation, and that two equally good candidates keep the
   annotation available for review. Use fixture facts for notes until the
   Markdown pack is ready. There is one format of
   the identity database and no migration.
5. **Switch public entry points.** Update `ast-summary` alongside changes to its
   facts export or retain a temporary adapter until it can migrate. Repeat the
   step 1 smoke check. Resolve configuration once, put printing and environment
   reads at the CLI, and use `Scippy::open(root).index()` as the library facade.

Done when SCIP and the store consume the fact set directly, the crate graph
matches design section 7, the identity cases pass, and the
consumer smoke check passes against the new projection.

## Step 5: generalise

Start with two small integration fixtures ahead of the full packs:

- **Markdown to Python.** Resolve a Markdown path with a line anchor to a
  Python declaration in the same inventory. Add a heading fragment whose slug
  differs from its text so Markdown anchor normalization is exercised.
- **Rust.** Start from [the Rust spike](spikes/rust-pack/engine_test.rs). Add a
  `crate::` import and an example where a type and value share a spelling,
  with references that distinguish their namespaces. Add a positional
  shadowing case if the fixture exposes a difference from Python.

Build only the parts of each pack needed for these fixtures. Keep the existing
Python fixture comparison active. Grow the kernel alongside the fixture that
uses each change:

1. Namespaces on definitions and references, the fold key in the index, and
   distinct keys for names that share a spelling across namespaces.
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

Record the pack data, glue, hooks, and kernel changes each fixture required.
If a pack needs a hook that can see facts or the resolver, or the cost exceeds
the bounds in design section 9, revisit the shared lookup model before
expanding the packs.

Done when both integration fixtures run through the shared resolver, the
Python reference comparison passes, and the cost report names the changes
outside the pack folders.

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
- **Rust** at tier 1, grown from the step 5 fixture. Record every file and
  line needed across queries, manifests, glue, hooks and kernel changes.
  Check lexical and cross-file resolution on a real project as well as in
  the fixture. Record any semantics still outside the pack's tier.

Done when the CLI and library can index a mixed project with all three packs.
Check the notes-to-code link in the exported facts and run the annotation
scenarios against facts produced by the Markdown pack.

## Step 7: measure

- Score Python on the six oracle corpora and compare with step 1, including
  per-project and per-kind coverage and target-set differences.
- Measure wall time and peak memory on the largest corpus. Measure one
  fresh run and one edit-and-reindex run on a representative notes and code
  project before deciding whether to add incremental indexing.

Done when the results record the candidate, baseline, corpora, commands and
intentional differences. Name any unavailable corpus or host and the specific
measurement it prevented.

## Completion check

- The public library and CLI use one resolver and one typed fact set. The
  dependency tree shows that the Stack Graphs fork has been removed.
- The three built-in packs meet their documented tiers. The mixed-project
  fixture proves note-to-code links and explicit ambiguity or missing targets.
- Facts and SCIP come from the canonical result. The annotation rebind
  tests pass, and `ast-summary` indexes and exports a fresh project.
- Temporary shims have been removed or have a named consumer and removal step.
  The full gate passes, and the final comparisons and measurements are recorded.

## Open decisions

- Decided by the owner on 2026-12-27: Scippy has no licence file.
- Open: the copying terms of third-party files. `packs/python/data/builtins.py` is derived from
  typeshed, and its header names the source and its terms; the owner still needs to confirm them.
  Verify source and copying terms before more third-party files come into the tree.
- Decided by the owner on 2026-12-25: to use notes and code together is a goal of the library. The
  Python, Rust and Notes packs all stay on by default, and no flag turns them on. The defects of the
  Notes pack in [step 6 of the review](#step-6) come first in the work that follows.
- If the examples in step 5 expose a limit in the lookup model, record the
  evidence and choose an adjustment under design section 9 before finishing
  the affected pack.

## Progress

Implementation baseline is `d0cd21f`. Steps 1 to 4 and 7 are done. Steps 5 and 6 are in use, with
gaps that the table names. [The review](#review-of-steps-1-to-6) lists the open defects, and
[the open points of Go](#open-units-members-and-go) those of the fourth language (2026-12-27).

All of this work is on `main`, on top of `d0cd21f`, and pushed. "Working tree uncommitted" below is the state while each step
was in progress.

| Step | Status | Commit or lane | Verification and artifact locations |
| --- | --- | --- | --- |
| 1 | Done | Baseline `d0cd21f` detached; working tree uncommitted | Binary `~/.local/state/scippy/step1/scippy-d0cd21f` (SHA-256 `6dc50b23…`; recipe `devenv shell -- cargo build --locked --release -p scippy-cli --bin scippy`). Reference set `~/.local/state/scippy/step1/reference-d0cd21f/` (48 cases: 27 Python fixtures, 18 CLI identity fixtures, CLI export/query, rich; inputs snapshotted, `SHA256SUMS`; self-check 0 diffs in `reference-selfcheck.txt`). Scores and link differences in `scripts/oracle/RESULTS.md` (Run 2026-12-25), runs in `~/.local/state/scippy/step1/runs-new-engine/` and `runs-baseline-engine/`, per-kind report `link-reports/all.md` + `all.json`. Consumer smoke `~/.local/state/scippy/step1/consumer-smoke/` (fixture `packages`, `ast-summary run --dry-run`, wrapper adds `--engine scippy` only to `index`; 15 planned units, 8 pages; exported 22 definition sites and 23 references; `input_complete=true`, `analysis_exact=true`). Checks: `python3 -I scripts/oracle/test_oracle.py` (46 OK), bash -n and py_compile on new scripts, `git diff --check`. No active code lane touched resolver/packs/scripts; `project-meta` carries metadata/proposals only and the testee worktree was clean at `d0cd21f`. |
| 2 | Done (2a–2e) | `d0cd21f` + working tree uncommitted | 2a: Python data copied to `languages/python/pack/data`, own model/manifest/repair/naming, pack embedded once; reference compare 0 diffs (`step2a-reference.txt`). 2b: new engine sole Python path, `--engine` and other packs removed; `reference_set` diff only expected `input_digest` change from removed TypeScript support inputs and dropped mixed-package outputs. 2c: Stack Graphs core path, fork deps, cache/memo/session/limits and flags removed; `cargo tree -p scippy-cli` has no `stack-graphs`, `controlled-option` or `zstd`; Rust lines `81019 -> 48453` (core `18090 -> 10672`), clean release build `7m22s -> 2m42s` (`build-release.log`, `step2-clean-build.log`). 2d: tree-sitter 0.27.3 + tree-sitter-python 0.25.0; receiver queries updated for leading comments; unknown predicate/directive load error and grammar ABI load error added; `cargo test -p scippy-engine` 228 passed. 2e: README replaced with design concept/current usage, `PORTFOLIO.md` removed, `.siteman` Loci/TypeScript parts removed, stale document refs removed, CHANGELOG entry added, `.gitignore` covers `target*/`. Final checks: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (all pass, 3 ignored), reference compare `~/.local/state/scippy/step1/step2-final-compare.json`: pure-Python cases have same SCIP bytes/report/export value except all `revision.input_digest` values (removed TypeScript support inputs and request option string) and `py314` report diagnostics `4 -> 1` (new grammar parses `except` lists and t-strings natively; `typeparams.py` still repaired); mixed `fixtures/cli/export` and `query` differ because Loci notes are no longer claimed (export declarations 38 -> 30; query `latin1.md` no longer lost, exit 3 -> 0). Consumer smoke `step1/consumer-smoke-step2`: `ast-summary run --dry-run` with current binary passed, same 15 units/8 pages, input complete/exact. |
| 3 | Done ([review](#step-3)) | `d0cd21f` + working tree uncommitted (kernel lane) | Cycle-aware query store (`crates/scippy-engine/src/store.rs`), type fixed-point without depth, central evaluator budget (`MAX_EVAL_DEPTH=256`, `MAX_EVAL_WORK=4_000_000`) with cached costs and limit clearing, no depth arguments in resolver/typing/values/references/order; public `FileFacts`/`Drafts` input contract, `ParsedFiles::from_facts`, and hand-written facts test (`tests/hand_facts.rs`); forward strings/embedded code represented as expression facts and names stored on refs. Tests: `cargo test --workspace` (engine 230 + memo_order 6 + hand_facts 1), `memo_order.rs` adapted from spike; reference comparison saved in `~/.local/state/scippy/step3/reference/` and `compare-vs-step2.json`. Versus Step 2: only `corpus/rich` has 14 references (10 net report counts) change between `receiver-unknown` and `member-not-found`, from forward-annotation facts and the larger budget; no resolved/ambiguous target changes. Pure alias cycle reason is now `cyclic` (`Reason::Cyclic`). Licence still open. |
| 4 | Done ([review](#step-4)) | `main` | `Snapshot` in `crates/scippy-model/src/canonical.rs`, `crates/scippy-scip`, `crates/scippy-store` (facts format 18, identity format 2) and the library `crates/scippy`. The command line publishes and reads through them, and `scippy-metalayer` is deleted. Tests: `crates/scippy/tests/it/{annotations,scip,facade}.rs`, `crates/scippy-store/src/identity/`, `crates/scippy-store/tests/it/`, and `crates/scippy-cli/tests/it/`. |
| 5 | Mostly: a pack is a data folder, and Go was added as data only (2026-12-27). Items 2, 5 and 6 are open ([review](#step-5)) | `main` | `crates/scippy/tests/it/{mixed,rust_pack}.rs`. Namespaces are a value and type split. Markdown links resolve in `crates/scippy-core/src/links.rs`, after the kernel and not in it. No cost report was written: `packs/rust/RESOLUTION.md` lists the files only. |
| 6 | Mostly: Python, Rust and Go are in use, Notes has gaps ([review](#step-6)) | `main` | Packs `packs/{python,rust,go}` and `languages/notes`, all in the registry of the command line. Reference compare `~/.local/state/scippy/step6/compare-vs-step1.json`: `fixtures/cli/export` and `query` differ because Notes claims `.md` files again, and `latin1.md` is a recorded loss (exit 3). Reproductions: `~/.local/state/scippy/step7/review-repros/{rust,notes}/`. |
| 7 | Done | `d0cd21f` + working tree uncommitted | Binary `~/.local/state/scippy/step7/bin/scippy` (SHA-256 `a47b2088…`). All scores of the six corpora equal step 1 (94.0814% strict recall, 97.9963% strict precision). SCIP is byte-identical for five; stdlib differs because its step 1 answer was random. pydantic-ai takes 13.4 s and 302 MB (step 1: 13.6 s, 449 MB). Fresh index of this repository 7.2 s, after an edit 4.5 s: no incremental index now. Reference compare: 4 of 48 cases differ, see the log. Consumer smoke passes with no difference. Results in `scripts/oracle/RESULTS.md` (Run 2026-12-25, step 7), artifacts in `~/.local/state/scippy/step7/`. Full gate `devenv shell -- testee verify`: GREEN, 4 of 4 checks, 777 tests passed and 3 slow ones skipped (run `20261226T010758Z-302a0a89c405`). After it, only this entry and its log line changed. |

## Review of steps 1 to 6

Five independent reviews on 2026-12-25 checked the work against this guide. "Fixed" means fixed on
that day, with a regression test unless the entry says otherwise. All other entries are open.

### Steps 1 and 2

- Fixed: the Nix package named the removed fork and had no `packs` folder. Checked by evaluation;
  it has no test, because the gate does not build it.
- Fixed: tests of functions that still ship were deleted. The tests of the `metalayer` commands with their
  JSON schemas and golden files are back, and so are those of `--strict`, `--strict-scope`,
  `--replace-root-set`, path clashes and names that are not UTF-8, the Python end-to-end tests and the
  digest tests. Tests of features that are gone did not return: the graph cache, reuse of roots, search
  limits, vaults with extra roots, and TypeScript.
- `scripts/reference_set.py capture` finds 21 of the 48 cases without a word, because the Python
  fixtures were deleted. `compare` still works: it uses the saved inputs of step 1. It passes over a
  missing report, does not read stderr, and shows only the first difference of a JSON file.

### Step 3

- Fixed: a loop over an iterator that returns itself recursed with no evaluation frame and overflowed
  the stack. This stopped the index of pydantic-ai. The baseline stopped it by a depth argument.
- Fixed: `A[Self, Self]` doubled a type at each call. `MAX_ARGUMENT_ATOMS` bounds the arguments of a
  written type.
- Fixed: the random order of a hash map decided which binding of `self` declares a field. The
  baseline has this defect too, so its answers vary from run to run.
- Fixed: a type that grows at each round, as in `x = x.wrap()` with `-> "A[Self]"`, was cut off after 32
  rounds, and only the member that was asked first got the unknown part. Now arguments that nest deeper
  than `MAX_CYCLE_NESTING` in a cycle are unknown, so the growth ends and the class stays known. A type
  that still never settles reports a limit, `too-deep`.
- Fixed: the order of the questions could turn `too-deep` into a resolved answer. More general, a cycle
  whose answers can go back to nothing has more than one end, and the first question chose it. Now an
  answer in a cycle comes from rounds that do not depend on the question
  ([the store of answers](design.md#the-store-of-answers)).
- Fixed: import cycles took exponential time, and a star import that is part of a cycle hid an earlier
  one. `crates/scippy-engine/src/names.rs` finds the names of modules with a search in a graph, in linear
  time and with no limit. All modules of an import cycle now give the same answer for a name: what the
  cycle finds outside itself. This changes answers in small cycles too, from `cyclic` or
  `partly-outside` to the declaration. The tables in `crates/scippy-engine/tests/it/cycles.rs` list them.
- `SCIPPY_RANDOM_CASES` and `SCIPPY_RANDOM_SEED` make the tests of random projects in `cycles.rs` (Python
  and Rust) as long as you like.

### Step 4

The command line publishes and reads through `scippy-store`, and `scippy-metalayer` is gone. There is one
format of each database and no code for an older one.

- The facts database holds the `Snapshot` itself, one JSON text for each value, in place of 20 tables with
  views, publish keys and incremental deletes. A read command loads the snapshot and asks it. For
  `pydantic-ai`, the largest project of the corpora, that takes 0.7 s; `check`, `show` and `files` took
  0.02 to 0.2 s before. `relations` and `export` take as long as before.
- A run writes the facts, commits the identity, and commits the facts, under one lock.
- Fixed: the first binder moved annotations to unrelated declarations, never read the vetoes, and lost
  annotations on normal moves. It is gone. `crates/scippy-store/src/identity/rebind/` has the tiers of
  `scippy-metalayer` over the `Snapshot`, and both families bind in one transaction.
- The store is stricter than `scippy-metalayer` was, on purpose. That engine bound an equal name in another
  file, or an equal heading under another parent, also when the content was another one, with the flag
  `moved`. The store leaves the annotation where it was, `ambiguous`, with the new place as a candidate.
  The same holds for two empty files, for a new declaration at an old address, and for equal headings that
  both changed. A review keeps its candidates until they are gone, taken or rejected.
- An equal address is no proof either when the content at it belonged to another declaration. Two functions
  or two notes that swap names keep their annotations with their content, and the store flags the move.
  When only the old text has a new place and other text has the old name, it can be a rename or a copy with
  an edit, so the annotation waits for review with both places as candidates. The same holds when two
  texts of less than 10 words changed places. A deleted text with a new one of the same name is an edit.
- An independent review attacked the store with about 350 random histories. It found nine ways to attach an
  annotation to something else and two ways to strand one. Seven of the nine are fixed, and both of the two;
  `crates/scippy/tests/it/annotations.rs` has a test for each. Two stay, by choice. A function that is defined
  twice in a file is one entity, because it has one symbol. And when two or more functions show that a file
  was renamed, a third one that was rewritten in the same step follows with the flag `moved`.
- Fixed in the engine: the digest of a body left out the text of a Python string around an
  escape such as `\n`. The digests of such bodies change once, at the first run with the new version.
- The notes pack gives a digest of each section. With it, the store finds a renamed heading and sees that two
  equal headings changed places.
- Fixed: `Snapshot::canonicalize` did not change the indexes when it sorted files and outside entities.
- Fixed: publishing a Rust project failed on a foreign key, and replacing the facts took quadratic time.
- Fixed: the SCIP output of the facade made one global symbol of the local names of different files (`scip
  lint`: 5,208 errors on rich). The second encoder is gone. The facade gives the same bytes as the command
  line. `scip lint` finds no error in them, apart from one that comes and goes between runs on one file.
- Fixed: nothing read `[symbols]` of a pack. It now names the symbols.
- Fixed on 2026-12-27: `a.md` with the heading `# b` beside `a/b.md` stopped a run with a symbol collision.
  A heading has the symbol `a/b#` now.
- Open: groups of very many declarations with an equal signature or body still take quadratic time. 500
  equal headings that all change take 7 s in a debug build.
- Open: a rejected move does not come back at the same name. When the rejected declaration gets another name
  before the next run, the store can suggest it again, with the flag `moved`.

### Step 5

- Not built: one container lookup with an export policy, project and file-relative path bases,
  folding, layers and `injections.scm`, and sub-capture.
- The kernel does not resolve Markdown links, so "both fixtures run through the shared resolver" is
  not met.

### Step 6

- Fixed: the ignore files that the Notes pack reads hid Python and Rust files, with no loss reported.
- Fixed: a crate with `src/lib.rs` and `src/main.rs`, or the notes `x.md` and `x.md.md`, could stop the
  whole run with a symbol collision.
- Fixed: a heading or block on the first line of a note was lost.
- Fixed: Rust gave wrong targets for names that a pattern, a closure or a type parameter binds, for the
  parts of `X::name`, for methods and for inline modules, and a workspace got no links between files.
  `packs/rust/RESOLUTION.md` has the rules, what stays missing, and the comparison with `rust-analyzer`.
- Fixed: the links of notes were not in the SCIP file. A link that left the project reached a file of
  the same name in it, a repeated heading resolved to the first one, a line of code could resolve to a
  parameter, and links and headings in code blocks counted.
- Fixed: Markdown files used up the input limit of the code, and one that was not UTF-8 changed the exit
  code of a Python project from 0 to 3. `input_complete` stays false for it.
- Fixed on 2026-12-27: the id key of a note is a setting (`scippy.toml`), and the ignore files of every
  folder, `.git/info/exclude` and the global one of git count. On 130 random trees the same notes stay as
  with `git ls-files`. The ignore files of the folders above the project root are not read. A link to
  a file or a folder that no pack indexes has the state `unindexed` and the reason `not-indexed`. A link
  with the state `missing` and the reason `outside-project` leaves the project: it has no state of its own.
- Open: `check` does not see a new file that no pack indexes and that a wikilink reaches by name from
  another folder. The run stores no hash for a file that it skipped, such as one that is too large or not
  UTF-8, so `check` also does not see that this file was fixed or removed. A probe holds only whether something
  exists, so a file that a Markdown link names and that becomes a folder, or the reverse, is not noticed.
  Neither is a new symbolic link, a file that a link to the same content replaces, nor a new folder that cannot be
  read.
- Open: the front matter is read line by line. A list in brackets over several lines, a value on the line after its
  key, and tags or aliases inside `{ }` are not read. The lines of a text block (`|` or `>`) are read as keys.
- The state `unindexed` depends on the files on the machine, also on git-ignored ones.
- Open: an ignore pattern can hide other notes than in git when it has a class with a `\`, a `[:name:]` that
  git does not know or a range that runs backwards, or a run of three or more stars.
- Fixed: a Markdown file that is a symbolic link gave the exit code 3. Projects often link `CLAUDE.md` to
  `AGENTS.md`. `input_complete` stays false for it.
- Fixed on 2026-12-27: the symbols of 4,622 notes took 16 s. The parser of `scip` 0.10.0 formats the whole
  symbol as text for each part of it, and each symbol was parsed twice to check it. Now its parts are checked.
- Fixed in `ast-summary` 0.6.0, released and installed with Scippy 0.8.0 on 2026-12-27: it leaves
  Markdown files out, unless `--notes` is given. Before, a dry run with one Python file and two notes went
  from 2 to 4 units and from at most 4 to at most 8 requests with the new Scippy. Now it stays at 2 and 4.
  0.6.0 also reads the new symbols of tags, and no longer passes the removed flag `--roots-links-only`.
- Fixed: the eight cases where the Python engine gave less than the Stack Graphs engine. No test is left in
  a module `open`. In five projects about 7,600 references more have a target, none lost its target, and the
  four that changed were wrong before (`list.extend` reached `Span.extend` in `rich`).
- Open: a class with several bases, of which one is a class that two branches declare, inherits nothing from
  that one. Each branch would give an order of its own.
- Open: a use of a name reads each binding of that name that the code at its place can see, and its
  answer can be all of them. The time of many such uses then grows with uses times bindings. With 4,000
  classes of one name, each with a use of a method, this is about 25 s. With 8,000 times `x = 1` and `x` at
  module level it is about 19 s (0.8.0: 39 s). The most bindings of one name in one scope found in five
  real projects (rich, scrapy, celery, mypy, pydantic-ai) is 21, so it is left as it is.
- Open: each `global` or `nonlocal` statement looks at every declaration of the file. 16,000 functions with `global x`
  and `x = 1` take about 11 s, and 4,000 take 1.3 s, as with 0.8.0.
- Open: a read of an attribute builds the list of all places that assign it, for each read. The time of a
  class with many methods that each assign and read one attribute then grows with the square of their
  number. With 16,000 such methods this is about 100 s, and 300 s with 0.8.0.
- Open: a union is that of the declared type. It does not follow every `isinstance` or `match`, so it can
  name a class that cannot occur at the place.
- Open: the parameters of `__new__`, an alias written `X: TypeAlias = …`, a call of an alias of a generic
  class, and the builtin members of a project class that extends a builtin class.
- Open: `match` with `case _`, `try` with `except`, and a branch that ends in `raise` or `return` do not hide an
  earlier binding, as an `if` with `else` does.
- Fixed: a member of a value with the type `A | B` was ambiguous with the kind `competing`, not `union`, and
  the SCIP file had no occurrence for the candidates. The engine now says that the object has several types
  (`Route::Union`). Before the refactor, the core guessed it from the owners of the candidates, which is wrong
  for Rust, where two traits can give one type the same name.
- Fixed: a member of more than four types, or of related classes that each set the attribute, stayed
  `competing` with no occurrence. The engine knows a union, so the limits of the core are gone.
- Fixed in `ast-summary` 0.6.0: the inventory test (`tests/test_fixture.py`, only with `AST_SUMMARY_SCIPPY`)
  follows the new Scippy. `pong.pong(n - 1)` and `ping.ping(n)` now resolve to the functions, which is right.

## Open: units, members and Go

- The module of a unit is found by the path of its first file only (`s/a.go::`), not by the paths of
  its other files: the identity store keeps one path for each entity.
- A declaration that changes its file and its text in one step waits for review. So does the
  annotation of a build variant when the file that the store holds goes and the other text differs.
- A name that one file declares twice has the digests of its first declaration only (as in Python), so a
  change of the second one is not seen. Across the files of a unit the digests are combined.
- Go: `packs/go/RESOLUTION.md` lists what has no target. Most of it needs the type arguments of generic
  code. Build tags have no meaning, so a name that two builds declare has two targets, and a method in a
  test file counts for the other code of its package too.
- Go: the version of the standard library in a symbol is a fixed `go1.26`. `scip-go` writes the version of
  the `go` line of `go.mod`, and a pack cannot put a value of a manifest there yet.
- Go: several `func init()` of one package share one symbol. A file that uses the `new(9)` of Go 1.26 has a
  syntax error in the grammar (0.25.0), and the run ends with exit code 3.
- Rust: a `use` path of very many names is slow: 250 names take about 1 s, 500 take 5 s, and 1,000 more
  than 30 s. Go and Python have the same with chains of thousands of members. No such code is known.
- Memory: the rows of the store, the snapshot and the SCIP bytes are all held at the end of a run
  (prometheus: 573 MB). To write the rows while they are made would save about 100 MB.

## Shims left behind

No old path is left. Python and Rust are data (2026-12-26): one generic pack, `DataPack`, reads the
`[symbols]` table, and `crates/scippy-packs` embeds the folders. The SCIP files of five Python projects are
the same bytes as before. In three Rust projects every place and target is the same, and a function in a type
now has the kind `Method`. A name outside a Rust project
has the kind `Unspecified` (it was `Variable`), and a module outside has the last part of its path as display
name (it was empty). The Python code that looked for the package folders of a project is gone: no
symbol depended on it.

2026-12-27: the Go pack (`packs/go`) is data, with no line of Rust for Go. The engine learned what Go
needs as general mechanisms: units, manifests in any grammar, and members outside their type.

Not built, and not hidden behind a shim: layers with included ranges and `injections.scm`, and the split of
one capture into named spans.

## Log

- 2026-12-25: design and plan written. Trunk was `673a093`.
- Revised against `d0cd21f` to cover cycle semantics, consumer cutover checks,
  early pack fixtures and durable annotation rebinding.
- Added startup, resume and completion instructions for a fresh session.
- 2026-12-25: step 1 baseline captured from `d0cd21f` (new engine `--engine scippy`).
  Reference set script `scripts/reference_set.py` (`capture`/`compare`); oracle scripts take
  `SCIPPY_ENGINE`; per-kind link report `scripts/oracle/link_report.py`. All six corpora were
  fetched and scored against scip-python 0.6.8 with both engines; results recorded in
  `scripts/oracle/RESULTS.md` under `Run 2026-12-25`. `ast-summary` smoke check passed on the
  fixed `packages` fixture with a disposable source copy and fresh scratch; baseline binary,
  reference inputs/outputs, corpus runs, and consumer export are under
  `~/.local/state/scippy/step1/`. Recorded intentional baseline-state differences between the
  two engines (new engine has no multi-symbol occurrences; 94.0814% strict recall over six
  corpora against stack-graphs 96.1183%, with per-kind target-set and judgeability details in
  `link-reports/all.md`); no Step 1 output changes were accepted or required. Licence remains
  open with the owner. Next: step 2a.
- 2026-12-25: step 2 complete (2a–2e). 2a moved the builtins/stub data into
  `languages/python/pack/data`, moved the Python model, manifest, repair and naming out of the
  legacy pack, and embedded the pack folder once; reference comparison was identical (48/48).
  2b made the Scippy pack the only Python path, removed `--engine`, TypeScript, Loci, `notes`, the
  notes protocol and the Loci oracle script; mixed non-Python fixtures differ as expected.
  2c removed the Stack Graphs binding engine, cache, memo/session, scheduler, limits, fork
  dependencies and flags; core Rust dropped 18090 to 10672 lines and clean release build 7m22s to
  2m42s. 2d moved to tree-sitter 0.27.3 and tree-sitter-python 0.25.0, fixed receiver queries for
  comments, rejected unknown query predicates/directives, and made rejected grammars report pack,
  grammar and accepted ABI range. 2e rewrote README, removed PORTFOLIO and Loci/TypeScript site
  docs and stale document references, added CHANGELOG entries and ignored `target*/`. Workspace
  tests, clippy, fmt and the consumer smoke check pass. Accepted reference differences are the
  removed-pack metadata/digests, the mixed export/query fixtures, and the three fewer Python 3.14
  repair diagnostics on `py314`. Next: step 3.
- 2026-12-25: step 3 complete. Added cycle-aware query store and deterministic evaluator budget (depth/work costs stored beside completed answers; cycle members kept provisional and not cached; limit clears all partial memo and reports `too-deep`). Removed all depth parameters from resolver, typing, values, references and order; type cycles use the shipped fixed-point evaluator with no round cap (budget bounds it). Added permanent `memo_order` regressions (six spike tests) and query/file visitation order tests including reasons/candidates; order cannot change answers or limits. Pure alias cycles now report `cyclic`. Exposed immutable file facts (`Drafts`/`FileFacts::from_drafts`, `ParsedFiles::from_facts`) and a hand-written facts resolver test without syntax parsing; refs carry input-side names and forward annotations/embedded code are expression facts, with no string syntax parsing in the kernel. Manifest interpretation and syntax repair remain on the input side (outside `Resolver`; Python repair is passed into `parse_with`). Reference compare vs Step 2: fixture outputs identical; `corpus/rich` changes 14 unresolved reference reasons (10 net between `receiver-unknown` and `member-not-found`) with no target changes. Gate commands run; artefacts under `~/.local/state/scippy/step3/`. Next: step 4.
- 2026-12-25: steps 4 to 6 built in part, in one working tree on the detached `d0cd21f`, with no commit
  per step. Step 4 added the canonical model, `scippy-scip`, `scippy-store` and the facade `scippy`.
  Step 5 added namespaces, the Rust fixture and the Markdown to Python fixture. Step 6 moved the
  Python data to `packs/python` and added the Rust and Notes packs to the command line. Accepted
  reference differences of step 6: `fixtures/cli/export` and `query` have notes again, and `latin1.md`
  is a recorded loss with exit 3.
- 2026-12-25: step 7. The first run overflowed the stack on pydantic-ai. The cause was the loop over an
  iterator that returns itself, not a type cycle. Five reviews of steps 1 to 6 followed, and the
  defects marked "Fixed" above were repaired before the final measurements. `import-cycle` is now
  `cyclic` for import cycles too. This corrects the step 3 entry: the evaluation budget does not bound
  the size of a type, so the round cap and a cap on type arguments are needed.
  Reference compare against step 1 (`step7/reference-full-diff.txt`, every difference and not only the
  first): 44 of 48 cases are equal apart from `input_digest`. `corpus/rich` has the 14 reasons of step
  3, and `py314` has the 3 fewer repair diagnostics of step 2. `fixtures/cli/export` and `query` have
  the pack `notes` in place of `loci`, with other symbol names and spans. `query` exits 3 for
  `latin1.md`, as in step 1, loses its 4 link occurrences in SCIP, and has 6 links that are missing now.
- 2026-12-25: build settings. The profile `gate` is gone, since it was equal to `dev` after step 2 and
  only built everything twice. The new profile `fast` is `release` with incremental builds. A wrapper
  drops two variables that hold the path of the checkout, so sccache can reuse Rust dependencies in
  another folder: 35 of 43 crates of `scippy-engine`, before it none. One build after a gate run
  reused only 2, so the reuse between the Testee slot and a checkout is not shown. The full gate is green with these settings (4 min 47 s), and the Nix
  package builds.
- 2026-12-25: links of notes (step 6), after the owner's decision that notes and code belong together.
  The rules follow the old Loci resolver: a Markdown link is a path, a tie has no winner, and only a
  wikilink searches by name. On the owner's notes (read only, 4,642 Markdown files) 511 wikilinks resolve (411
  before), 32 are a tie (56 before), and 175 links are outside the project. All 1,445 Python files are
  indexed (474 before). With the default limit 1,912 notes are still skipped, since they have 52 MiB in
  all. The SCIP files of `rich`, `scrapy`, `celery` and `mypy` do not change, and the consumer smoke
  check has no difference. Reference compare against step 7: 47 of 48 cases are equal apart from
  `input_digest`. `fixtures/cli/query` has 3 link occurrences more and exits 0. The baseline had a
  fourth, `[[target#Nope]]`: it linked to the note when the heading is missing, and now it is missing.
  The full gate is green (run `20261226T022106Z-a866f3f4a870`); after it only this entry changed.
- 2026-12-25: paths of source files in plain text, a total of 256 MiB for notes, and the exit code 0 for a
  note that is a symbolic link. The notes of the owner name source files about 38,000 times, and most of
  the files are in other projects. So a path counts from the folders above the note, there is no search
  by name, and a path that leads nowhere is no reference. In the notes 473 paths resolve, and 64 in this
  repository. All of a sample of 52 lead to the right file. A run on the notes (4,622 notes and 1,445
  Python files) takes 96 s and 807 MB, of which Python takes 64 s. The SCIP files of `rich`, `scrapy`,
  `celery` and `mypy` do not change, and the consumer smoke check has no difference.
  The full gate is green (run `20261226T030546Z-f8ce9e325b73`); after it only this entry changed.
- 2026-12-25: Rust links. The engine has a second lookup, for languages whose modules form a tree that the
  code declares (`crates/scippy-engine/src/modules.rs`, `packages.rs`). A pack turns it on with a `[modules]`
  table; Python does not use it. The Rust pack now covers modules, `use` trees, paths, crates of a workspace,
  patterns, generic parameters, and the parts of a type. Against `rust-analyzer` the right links go from 37% to
  84% in this repository and the wrong ones from 1.5% to 1 link; three crates that were not used for the work
  give 76% to 83% right. What is missing is mostly `value.member`, which needs type inference. All 782 crates of
  a local cargo registry index with no crash and no symbol collision, except that the five versions of
  `windows-sys` (30 MB each) were stopped after 60 s; one of them then ran to the end in 70 s (29 s before).
  This repository takes 7 s (4.3 s before). The SCIP files of `rich`, `scrapy`, `celery` and `mypy` do not
  change. Tools and results: `~/.local/state/scippy/rust-links/`. Next: the deleted tests of the `metalayer`
  commands, then the annotation store ([step 4](#step-4)).
- 2026-12-26: the tests of the shipping commands are back (see [steps 1 and 2](#steps-1-and-2)): 177 tests of
  the command line and 80 of the Python pack. 13 more state what the engine does not do yet. They found two
  defects, both fixed. The keys of all `--json` output were in alphabetical order since the refactor, because
  a removed dependency had turned `preserve_order` of `serde_json` on; the workspace now sets it. And the
  names of a module whose file starts with blank lines could not be reached from outside, in Python and in
  Rust, because the root node of the tree starts after them. The output for `rich`, `scrapy`, `celery`, `mypy`
  and the four Rust projects does not change, and the consumer smoke check has no difference.
- 2026-12-26: union links are back. In `rich`, `scrapy`, `celery`, `mypy`, `pydantic-ai` and the standard
  library, 431 references went from `competing` to `union`, and nothing else changed: no occurrence is gone.
  Against `scip-python`, 379 of the sets hold its target. In 32 it names only the class of one of our
  candidates, in 18 it takes an attribute called `type` for the builtin, and in 2 it names the annotation in a
  base class where we name the assignment in the subclass. The Rust links do not change, and the consumer smoke
  check has no difference. Next: the annotation store ([step 4](#step-4)).
- 2026-12-26: cycles in the engine. Import cycles of 24, 200 and 1,000 modules index in under a second (24 did
  not end before). The answers do not depend on the order of the files or of the questions: about 11,000 random
  projects with import cycles and type cycles, in Python and Rust, give one answer in shuffled orders, also
  near the depth limit. The first design failed this test in 1 of 2,000 projects, so the store now works in
  rounds. The SCIP files and traces of `scrapy`, `celery`, `mypy`, `pydantic-ai`, the standard library and the
  Rust projects do not change. In `rich` 40 references are new: `live.py` imports itself, and they now reach
  `Live` and its members, as `scip-python` says too. Indexing is not slower.
- 2026-12-26: an independent review of the cycles found no answer that depends on the order, in about 2,500
  more random projects. It found one crash and three slow cases, all fixed: `impl Self {}` in Rust overflowed
  the stack, a type that grows in several ways at once took 23 s, 200 names that pass 200 classes around took
  22 s, and each use of a type alias of itself took 28 ms. A type in a cycle now holds 64 members at most; a
  larger one is `too-deep`. Open: a name in a cycle that a test narrows can also keep the tested class, so a
  member of it can be `ambiguous` where one class is right.
- 2026-12-26: the annotation store ([step 4](#step-4)). Every scenario of the old engine runs on the new store
  with the real packs. In 64 commit pairs of four real repositories, no edit in place lost its entity. Of the
  declarations that were gone, the old engine attached 19 to something else and the new store 6, all flagged.
  In exchange, 12 declarations that moved now wait for review. Next: decide whether the command line and
  `ast-summary` switch to the new store.
- 2026-12-26: faster tests. Each crate has one test program (`tests/it/`), so an edit in the engine rebuilds its
  tests in 3.5 s (6.5 s before). The gate runs the tests of a program in one process, not each test in its own:
  each process loads the packs again, which takes 0.3 s. The same 1,240 tests take 212 s of processor time
  (451 s before). A light optimization of our own crates was measured and not taken: the rebuild after an edit
  costs more than the tests gain.
- 2026-12-26: the command line uses the new store, and `scippy-metalayer` is deleted, with its old formats,
  its migration and the second binder. On nine projects (`rich`, `scrapy`, `celery`, `mypy`, `pydantic-ai`,
  three Rust crates and the documents of this repository), `index`, `export`, `show`, `files`, `relations`,
  `edges` and `check` print the same values as before. Only the digest and the format version differ.
- 2026-12-26: one path from the engine to the facts. The core used to turn each target into text positions, join
  them again, build a result of text records, and make the fact set out of that. Now a pack names a target by its
  document and declaration, and the core writes entities, references and edges at once (`declare.rs`, `facts.rs`,
  `links.rs`, `hierarchy.rs`). The SCIP encoder reads the fact set. A pack has one contract (`language.rs`), and
  the notes pack is the one place that reads a link. The class order comes from the engine only. Gone are the
  flags and counters that did nothing. On the nine projects the SCIP files are equal byte for byte and all
  commands print the same values, without the fields that are gone. The exception is `mypy`: a base that adds no
  members, such as `Generic[T]`, no longer breaks the order of a class, so 6,021 references are new. Against
  `scip-python` the strict recall of `mypy` goes from 89.23% to 92.94%, the strict precision from 96.04% to
  96.06%, and no target is wrong.
- 2026-12-27: Go, the fourth language, as proof that a pack can be data only ([step 5](#step-5)). The engine got
  units (the files of a folder share their names), manifests that a grammar reads, prefixes of module paths,
  members outside the body of their type, bases by depth, and types without a name. The core gives each unit one
  module symbol, and the store keeps an annotation on a method that moves within its package or whose type is
  renamed. Two independent reviews with failing tests followed. They found wrong targets in the engine, notes
  that passed to a copy of a module, and names that were looked up in quadratic time (2,000 files in one
  package: 126 s, now 1.5 s). All are fixed.
  Against `scip-go` the pack was written with chi, toml and cobra. On six projects that it had never seen, it
  had 98.80% to 99.96% of the links right at first, with 6 wrong targets in 891,481. After the fixes that they
  showed, it has 99.51% to 100%, and none is wrong. An attack with rare but legal code found 15 more wrong
  targets, now fixed and kept in `packs/go/fixtures/traps`. `packs/go/RESOLUTION.md` has the tables.
  Python and Rust do not change: the SCIP files of eight projects are the same bytes as before the work, and
  the exports differ only in the digest of the input, which now holds the Go pack.
- 2026-12-27: speed. The query files of a pack run as one query, a requirement is cut into its parts once, and
  the store hashes its rows one by one. Processor time and peak memory: prometheus from 32.9 s and 682 MB to
  23.5 s and 573 MB, mypy from 10.7 s and 237 MB to 9.3 s and 220 MB. A file with 20,000 declarations takes
  7 s (123 s before).
- 2026-12-27: Notes. Tags in the text, reference links and percent codes were added and reviewed. The ignore
  files of the project root now follow the rules of git. Before, patterns such as `*.draft.md` or `out/*.md`
  hid nothing, so notes that the author wanted to keep out were indexed.
