---
title: Configuration
description: Configure project discovery, input size, and metalayer output.
weight: 20
---

## Project manifests

Python projects use `pyproject.toml` to identify packages, dependencies and package folders.
The pack reads the manifest of the project root and of each package folder.

## Input limits

`--max-file-bytes` and `--max-total-bytes` limit accepted input. A file over a limit is recorded as
a loss, and `input_complete` is false.

## Store

The metalayer and identity store are separate SQLite files. Keep them outside the project roots.
See [Index a project]({{< relref "../../guides/index-project" >}}) and
[Use the metalayer]({{< relref "../../guides/metalayer" >}}).
