---
title: Architecture
description: Follow source files through language packs, graph resolution, and SCIP output.
weight: 10
---

## Pipeline

Scippy discovers input files, loads project manifests, and sends supported files to language packs.
Language packs extract declarations, imports, and references. The Stack Graphs engine resolves references across files.
The core emits definition, import, and reference occurrences in the SCIP format.

## Language packs

Each pack handles language-specific parsing and facts. Python is the supported code pack.
Loci handles configured note vaults. TypeScript remains an experimental guard.

## Metalayer

The optional metalayer stores file, symbol, occurrence, reference, edge, and diagnostic facts in SQLite.
It stores no source text. Its view reads one revision in a transaction.
The identity store keeps entity IDs across supported edits and moves, but its schema and IDs are experimental.

## Index output

The indexer writes SCIP bytes to the selected output path.
An incomplete input run can still publish an index unless `--strict` makes the run fail.
See [result status]({{< relref "result-status" >}}) for exit codes.
