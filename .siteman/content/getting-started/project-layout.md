---
title: Project layout
description: See the main crates and language pack in the Scippy repository.
weight: 30
---

## Workspace structure

The repository is a Rust workspace. Its main areas are:

- `crates/scippy-model`: shared model and record types.
- `crates/scippy-engine`: the data-driven engine.
- `crates/scippy-core`: indexing pipeline and SCIP output.
- `crates/scippy-cli`: command line interface.
- `crates/scippy`: the library: index a project and publish it.
- `crates/scippy-store`: SQLite store, queries and annotations.
- `crates/scippy-scip`: SCIP encoder.
- `packs`: the language packs that are data, with their test projects.
- `crates/scippy-packs`: embeds these packs and lists the grammars.
- `languages/notes`: the Notes pack, which is code.

The design and plan are in `docs/design.md` and `docs/plan.md`. The README describes current
language support and how to run the library and CLI.
