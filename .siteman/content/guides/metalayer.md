---
title: Use the metalayer
description: Store index facts in SQLite and inspect the current revision.
weight: 20
---

## Publish a revision

The metalayer stores facts from one index run in SQLite. It is experimental. Scippy does not promise stable entity identifiers or a stable schema.

```sh
mkdir -p .state
scippy index ./project --output ./index.scip --metalayer ./.state/metalayer.sqlite
```

The metalayer keeps the latest revision. The identity store sits beside the database by default.
Use `--identity PATH` to choose its location or `--no-identity` to disable it.

## Inspect the database

Show the revision and counts:

```sh
scippy metalayer show --db ./.state/metalayer.sqlite
```

List files with `files`, inspect relationships with `relations` or `edges`, and explain a dependency with `explain`.
Use `export --json` to print the files, definition sites, references, and edges for one revision.

## Check freshness

Run `check` to compare the stored manifest with project files:

```sh
scippy metalayer check --db ./.state/metalayer.sqlite
```

Exit code `0` means fresh. Exit code `3` means stale. See the [CLI reference]({{< relref "../../reference/cli" >}}).
