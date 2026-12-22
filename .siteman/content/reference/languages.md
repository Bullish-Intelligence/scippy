---
title: Language support
description: Check the documented support state for each built-in language pack.
weight: 30
---

## Python

The Python pack is supported. It reads `.py` files and `pyproject.toml`, resolves absolute and
relative imports across files, and understands classes, inheritance, written types, members and
standard-library builtin stubs. Its data is the folder `packs/python`.

## Rust

The Rust pack is early. It reads `.rs` files and links functions, structs, parameters and `let`
names in one crate, by name only. It does not read `Cargo.toml`, so it does not link the crates of
a workspace. Some names link to a wrong target.

## Notes

The Notes pack is early. It reads every `.md` file and links headings, block anchors, wikilinks and
Markdown links, also to code. It reads the ignore files of the project root for notes only. Some
link forms are not read.

## Check packs

Run `scippy languages` to list the packs built into the installed command.
