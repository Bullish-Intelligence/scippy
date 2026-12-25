# Spike sources

These files are evidence for [../design.md](../design.md). They are copies of
code that ran in scratch directories during the architecture study of
2026-12-24 and 2026-12-25. They are not part of the workspace, they are not
built, and they are not maintained. Delete a folder once the step that it
informs has landed.

| Folder | What it is | Informs |
| --- | --- | --- |
| `memo-order/memo_order.rs` | Six tests that show the present resolver giving different outcomes for the same reference in a different statement or file order. It was an integration test of `scippy-engine` (`tests/memo_order.rs`). | Plan step 3. The new kernel must pass the same inputs in every order. |
| `cycle-store/hand.rs` | A model kernel with no framework: a 46-line cycle-aware store, and name lookup, class order, types and members on top of it, for a tiny Python-like language with hand-built facts. | Plan step 3. This is the shape of the store of answers. |
| `cycle-store/salsa.rs` | The same model kernel on salsa 0.29.0. Its answers were byte-identical to `hand.rs`. | The record of why salsa is not adopted now, and the mapping if it ever is. |
| `rust-pack/` | A minimal Rust-language pack on the present engine: `pack/` is the data (52 lines), `lib.rs` the glue, `adapter.rs` the 139-line core adapter that only type-checked, `engine_test.rs` the passing cross-file test. It needed `tree-sitter-rust =0.23.2` because the workspace pins tree-sitter 0.24. | Plan steps 5 and 6. It measures what a pack costs and lists what does not fit (`let` shadowing, `crate::` paths, the adapter). |
| `runtime-grammars/main.rs` | A benchmark binary on tree-sitter 0.27.3 that parses a tree of files with a compiled-in grammar, a `dlopen` library, or a WebAssembly grammar, runs query files from disk, and parses Markdown as three layers. | Plan step 2 (the move to tree-sitter 0.27) and the grammar abstraction of step 5. |

## Results in short

- Order dependence in the present resolver: confirmed by five of six tests
  failing before a fix; a 170-line patch made all six pass with the 154 existing
  engine tests unchanged. The patch is not kept, because the cycle-aware store
  removes the cause.
- Cycle-aware store: same answers in forward, reversed and eight shuffled orders
  for value chains, class chains, value cycles, alias cycles, import cycles and
  class cycles. A chain of 10,000 passes on the default stack in release; a
  chain of 100,000 needs a 1 GB stack thread.
- Runtime grammars, CPython `Lib/` (33.2 MB), heavily loaded machine, compare
  ratios only:

  | | compiled in | `dlopen` | WebAssembly |
  | --- | --- | --- | --- |
  | Parse, 1 thread | 2.80 MB/s | 2.60 to 2.74 | 1.38 to 1.62 |
  | Parse, 4 threads | 6.88 to 7.11 MB/s | 6.24 to 6.67 | 4.05 to 4.22 |
  | Grammar load | 0.01 ms | 0.13 ms | 81 ms (Python), up to 343 ms (Markdown) |
  | Release binary | 4.66 MB | 3.28 MB | 18.9 MB |
  | Unique crates | 15 | 14 | 96 |
  | Clean build, `-j 4` | 146 s | 111 s | 1,063 s plus cmake |

- One API change to expect on tree-sitter 0.27: `QueryMatch.captures` is a
  method, `captures()`.
