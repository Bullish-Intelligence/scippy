---
title: Configuration
description: Configure project discovery, input size, caching, and metalayer output.
weight: 20
---

## Project manifests

Python projects use `pyproject.toml` to identify packages and dependencies.
TypeScript discovery reads project manifests such as `package.json` and `tsconfig.json`.
The Loci pack reads `.loci/vault.toml`, including `[[root]]`, `roots_file`, and `[policy] ignore_file`.

Each code root resolves its own code. A root can see another root through its manifest.
`scippy index --project-root-only` ignores every extra root. A link that would reach a root is then missing.
`scippy index --roots-links-only` reads the roots but parses none of their code. Links from notes into a root resolve, and the linked files are stub documents.
An ignore rule or `discovery.exclude` hides a path from every pack.

## Input and search limits

`--max-file-bytes` and `--max-total-bytes` limit accepted input.
`--max-work`, `--max-queue-len`, and `--max-arena-cells` bound reference searches.
When a search reaches a limit, its reference can have no target or a limited nearest binding.

## Cache and storage

The graph cache defaults to the user's cache directory. `SCIPPY_GRAPH_CACHE` can set a path or `off`.
The metalayer and identity store are separate SQLite files. Keep them outside the project roots.
See [Index a project]({{< relref "../../guides/index-project" >}}) and [Use the metalayer]({{< relref "../../guides/metalayer" >}}).
