---
title: Architecture
description: Follow source files through data packs, file facts, one resolver and SCIP output.
weight: 10
---

## Pipeline

Scippy discovers input files, reads project manifests, and sends supported files to a language
pack. A pack turns one file into pure file facts: scopes, definitions, references, expressions and
edges. The kernel resolves references across files with one resolver and produces a canonical fact
set. The store, SCIP export and report are projections of that fact set.

## Packs

A pack is a data folder with a manifest, tree-sitter queries and optionally pure glue functions.
Python, Rust, Go and Notes are the built-in packs. A pack never resolves its own references.

## Store

The optional metalayer stores the fact set in SQLite: files, entities, references, edges and
diagnostics. It stores no source text. A read command loads the last revision and queries it. The identity store
keeps entity IDs across supported edits and moves, and annotations attach to entities.

## Index output

The indexer writes SCIP bytes to the selected output path. An incomplete input run can still
publish an index unless `--strict` makes the run fail.
See [result status]({{< relref "result-status" >}}) for exit codes.
