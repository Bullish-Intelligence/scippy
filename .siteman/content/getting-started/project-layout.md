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
- `crates/scippy-metalayer`: SQLite store, queries and annotations.
- `crates/scippy-cli`: command line interface.
- `crates/scippy`, `crates/scippy-scip`, `crates/scippy-store`: a new library facade, encoder and
  store. They are not ready for use.
- `languages/python`, `languages/rust`, `languages/notes`: the code of the packs.
- `packs`: the data of the packs.

The design and plan are in `docs/design.md` and `docs/plan.md`. The README describes current
language support and how to run the library and CLI.
