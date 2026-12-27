---
title: Index a project
description: Configure inputs, limits, output, and strictness for an indexing run.
weight: 10
---

## Run the indexer

The `index` command accepts a project root. It writes `index.scip` by default.

```sh
scippy index ./project --output ./build/project.scip
```

Scippy indexes Python, Rust, Go and Markdown files, and reads the `pyproject.toml` manifests of Python
projects. `Cargo.toml` files tell which crates of a workspace use each other. The Markdown support is early.

## Set limits

`--max-file-bytes` sets the file size limit. Its default is 1 MiB.
`--max-total-bytes` sets the total accepted input of each language. Its default is 32 MiB, and
256 MiB for notes. Notes and code have separate totals, so many notes do not push out source files.
`--jobs` sets the number of jobs. Its default is the number of logical cores.

Use `--strict` when incomplete input must fail the run. Use `--json` for a machine-readable result.
See [CLI reference]({{< relref "../../reference/cli" >}}) for all options.
