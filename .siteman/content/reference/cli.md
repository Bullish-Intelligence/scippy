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
|`scippy metalayer COMMAND`|Read and annotate a metalayer database.|

Run `scippy --help` or `scippy COMMAND --help` to see the installed command help.

## Index options

|Option|Purpose|
|---|---|
|`--output PATH`|Set the SCIP output path. The default is `index.scip`.|
|`--max-file-bytes N`|Set the largest accepted file. The default is 1 MiB.|
|`--max-total-bytes N`|Set the total accepted input of each language. The default is 32 MiB, and 256 MiB for notes.|
|`--jobs N`|Set the number of jobs.|
|`--trace PATH`|Write one line for each reference.|
|`--metalayer PATH`|Publish the analysis to a SQLite database.|
|`--strict`|Fail when the run loses input.|
|`--strict-scope PATH_PREFIX`|Fail only when the run loses input inside this path prefix. Repeat for more prefixes. Implies `--strict`.|
|`--json`|Print a JSON result envelope.|

## Metalayer commands

Metalayer commands take `--db PATH`. They include `show`, `files`, `relations`, `edges`, `explain`,
`export`, `check`, `entity`, and `annotate`. Most commands accept `--json` and `--limit N`.
See [Use the metalayer]({{< relref "../../guides/metalayer" >}}) for examples.
