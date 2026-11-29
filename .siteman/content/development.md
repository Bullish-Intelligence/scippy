---
title: Development
description: Build, check, and test Scippy from its repository.
weight: 50
---

## Set up the repository

Install the official SCIP CLI v0.10.0 for the test suite. Enter the repository devenv to use the pinned Rust toolchain and project commands.

## Run the verify gate

Run the repository gate before you land a change:

```sh
devenv shell -- testee verify
```

The gate runs formatting, lint, type checks, and the fast workspace tests.
Slow, performance, and load-sensitive tests are opt-in under `opt:slow`.

## Run the quick check

Use the quick check during an edit:

```sh
devenv shell -- scripts/verify.sh
```

The quick check runs formatting, lint, and library tests. It does not replace the verify gate.

## Repository references

Read the [project README](https://github.com/Bullish-Intelligence/scippy) for the support matrix and known limits.
Read the [changelog](https://github.com/Bullish-Intelligence/scippy/blob/main/CHANGELOG.md) for release changes.
