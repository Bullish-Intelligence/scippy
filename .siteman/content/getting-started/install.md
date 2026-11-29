---
title: Install
description: Install Scippy with Nix or build it from the repository.
weight: 10
---

## Install with Nix

The repository flake provides the `scippy` package for Linux x86_64 and aarch64.
Build and run the default package with Nix:

```sh
nix build github:Bullish-Intelligence/scippy
./result/bin/scippy --help
```

The Nix package build does not run the test suite.

## Build from source

The development environment provides the Rust toolchain and project tools.
Clone the repository, enter its root, then build the command:

```sh
devenv shell -- cargo build --release
target/release/scippy --help
```

The repository tests run in its devenv. See [Development]({{< relref "../../development" >}}).
