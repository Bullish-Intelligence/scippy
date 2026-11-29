---
title: Quickstart
description: Build a SCIP index from a project directory.
weight: 20
---

## Create an index

Run `scippy index` with a project root and an output path:

```sh
scippy index ./my-project --output ./index.scip
```

Scippy reads supported project files, resolves names across files, and writes a SCIP index.
The graph cache is on by default. It is disposable and can be removed at any time.

## Read the result

Exit code `0` means the run completed with all input and exact analysis.
Exit code `3` means the run finished with lost input or a bounded analysis.
Exit code `1` means the run failed. Exit code `2` means the command line is invalid.

Use `--strict` to fail when Scippy loses input. A strict failure writes no SCIP file.
Use `--json` to print a JSON result envelope to standard output.

## Continue

See [Index a project]({{< relref "../../guides/index-project" >}}) for limits and cache options.
