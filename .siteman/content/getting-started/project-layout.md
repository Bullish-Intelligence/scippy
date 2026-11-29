---
title: Project layout
description: See the main crates and language packs in the Scippy repository.
weight: 30
---

## Workspace structure

The repository is a Rust workspace. Its main areas are:

- `crates/scippy-cli`: command line interface.
- `crates/scippy-core`: indexing pipeline and SCIP output.
- `crates/scippy-metalayer`: SQLite storage and query operations.
- `languages/python`: Python language pack.
- `languages/typescript`: experimental TypeScript language pack.
- `languages/loci`: Loci notes pack.

The `docs` directory contains the notes protocol. The README describes the current support limits.
