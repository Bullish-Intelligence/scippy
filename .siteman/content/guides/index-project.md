---
title: Index a project
description: Configure inputs, limits, output, and graph caching for an indexing run.
weight: 10
---

## Run the indexer

The `index` command accepts a project root. It writes `index.scip` by default.

```sh
scippy index ./project --output ./build/project.scip
```

Scippy accepts Python source and projects with Loci configuration. It also reads TypeScript files, but that pack is an experimental test guard.

## Set limits

`--max-file-bytes` sets the file size limit. Its default is 1 MiB.
`--max-total-bytes` sets the total accepted input limit. Its default is 32 MiB.
`--jobs` sets the number of shards to index at once. Its default is the number of logical cores.
`--memory-budget` limits the estimated memory of running shards. Its default is 50 GiB.

Use `--strict` when incomplete input must fail the run. Use `--json` for a machine-readable result.
See [CLI reference]({{< relref "../../reference/cli" >}}) for all options.

## Use the graph cache

Scippy reuses file graphs in a SQLite cache. The default path is `$XDG_CACHE_HOME/scippy/graph-cache.sqlite`, or `$HOME/.cache/scippy/graph-cache.sqlite`.
Set `SCIPPY_GRAPH_CACHE` to choose a path or set it to `off`.
Use `--graph-cache PATH` to set a path for one run, or `--no-graph-cache` to turn caching off.
The cache is disposable. A cache error disables the cache for that run and prints a warning.
