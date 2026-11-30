---
title: Command line
description: Review Scippy commands and common index options.
weight: 10
---

## Top-level commands

|Command|Purpose|
|---|---|
|`scippy index ROOT`|Index a project and write a SCIP file.|
|`scippy languages`|List built-in language packs.|
|`scippy notes`|Resolve versioned note facts from JSON lines.|
|`scippy metalayer COMMAND`|Read a metalayer database.|

Run `scippy --help` or `scippy COMMAND --help` to see the installed command help.

## Index options

|Option|Purpose|
|---|---|
|`--output PATH`|Set the SCIP output path. The default is `index.scip`.|
|`--max-file-bytes N`|Set the largest accepted file. The default is 1 MiB.|
|`--max-total-bytes N`|Set the total accepted input. The default is 32 MiB.|
|`--jobs N`|Set the number of shards that run at once.|
|`--memory-budget SIZE`|Set the estimated memory budget for running shards.|
|`--graph-cache PATH`|Set the graph cache path for this run.|
|`--no-graph-cache`|Disable the graph cache.|
|`--metalayer PATH`|Publish the analysis to a SQLite database.|
|`--strict`|Fail when the run loses input.|
|`--strict-scope PATH_PREFIX`|Fail only when the run loses input inside this path prefix. Repeat for more prefixes. Implies `--strict`.|
|`--project-root-only`|Index the project root only. Ignore every extra root, such as `[[root]]` and `roots_file` of a Loci vault.|
|`--roots-links-only`|Index the project root. Keep the extra roots as link targets: links into a root resolve, and no file of a root is parsed. Excludes `--project-root-only`.|
|`--json`|Print a JSON result envelope.|

## Metalayer commands

Metalayer commands take `--db PATH`. They include `show`, `files`, `relations`, `edges`, `explain`, `export`, `check`, `entity`, and `annotate`.
Most commands accept `--json` and `--limit N`.
See [Use the metalayer]({{< relref "../../guides/metalayer" >}}) for examples.
