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

The Rust pack reads `.rs` files and `Cargo.toml`. It follows modules, `use`, paths, generic parameters
and patterns, and it links the crates of a workspace to each other. It links fields, variants, methods
and constants that code reaches through a type or through `self`.

It does no type inference, so a field or a method of any other value, as in `value.name`, has no link.
The names of macros and the items that a macro makes have none either. A name that the pack cannot place
has no target. `packs/rust/RESOLUTION.md` has the full list and the measured accuracy.

## Go

The Go pack reads `.go` files and `go.mod`. It follows packages, imports, blocks and the types that the
code writes, so it links fields and methods too, also of embedded types. It skips what the go tool
skips: `vendor`, `testdata`, and names that start with `_` or `.`.

It does no inference of generic types, and it does not read the standard library or the dependencies, so
their members have no target. `packs/go/RESOLUTION.md` has the full list and the measured accuracy.

## Notes

The Notes pack is early. It reads every `.md` file and links headings, block anchors, wikilinks and
Markdown links, also to code. It reads `.gitignore`, `.ignore` and `.lociignore` of the project root,
with the pattern rules of git, and in this order: the last line that matches wins. They hide notes
only, never code. Ignore files in other folders and the global ones of git are not read. A pattern that is
not valid matches nothing, as in git. A file of the three that exists and cannot be read fails the run.

A Markdown link is a path, next to the note or from the project root. A wikilink also searches by the
name and the aliases of a note. `Note.md#setup-1` names the second heading `Setup`, and
`[[Note#Parent#Setup]]` the one below `Parent`. `app.py#L3` names the declaration at that line. A link
in a code block does not count. A link out of the project has the reason `outside-project`.

The path of a `.py` or `.rs` file in the text or in inline code is a reference too: `src/app.py`,
`src/app.py:12`, `src/app.py:12-20`, `src/app.py#L12` or `src/app.py::Class.method`. The path counts from
the folder of the note, and then from each folder above it up to the project root. A path that names no
file or no declaration of the project is only text, and the result does not list it.

The front matter is read line by line, not as full YAML. `tags` can be a list or a plain value, and commas
and white space separate its tags. `aliases` without brackets is one alias, also with a comma. A `#` at the
start of a value or after white space starts a comment, but `#tag` where a list item starts is a tag.

A tag in the text, such as `#area/sub`, is the same tag as one in the front matter, and the case of a tag does
not count. Reference links (`[text][label]`) work, and `%20` and the like are decoded in a path. A link to a
file or a folder that exists and that no pack indexes, such as an image, has the state `unindexed`, not
`missing`. So has a link to a symbolic link, which nothing follows. The state depends on the files that are on
the machine, also on files that git ignores, such as build output: two machines can give different states for
one commit.
`scippy metalayer check` looks again at the paths that such a link named, and walks the project to find new
files that a run would read, such as a note or a manifest. It does not search for the other files by name, so
it misses a file that no pack indexes and that appears for a wikilink in another folder than the note or the
root. It only asks whether something stands at a path, so it misses a file that becomes a folder, or the
reverse.

## Check packs

Run `scippy languages` to list the packs built into the installed command.
