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
Markdown links, also to code. It reads the ignore files of the project root for notes only.

A Markdown link is a path, next to the note or from the project root. A wikilink also searches by the
name and the aliases of a note. `Note.md#setup-1` names the second heading `Setup`, and
`[[Note#Parent#Setup]]` the one below `Parent`. `app.py#L3` names the declaration at that line. A link
in a code block does not count. A link out of the project has the reason `outside-project`.

The path of a `.py` or `.rs` file in the text or in inline code is a reference too: `src/app.py`,
`src/app.py:12`, `src/app.py:12-20`, `src/app.py#L12` or `src/app.py::Class.method`. The path counts from
the folder of the note, and then from each folder above it up to the project root. A path that names no
file or no declaration of the project is only text, and the result does not list it.

Not read yet: tags in the text, reference links and `%20` in a path.

## Check packs

Run `scippy languages` to list the packs built into the installed command.
