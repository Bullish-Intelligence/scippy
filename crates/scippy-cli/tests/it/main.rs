//! One test program for the `scippy` command line. Each file of this folder is a module.
//!
//! One program links the workspace once, where one program for each file linked it about thirty
//! times. The tests start the `scippy` binary or call the library, and none of them sets a
//! variable or the current directory of the test process. A test sets variables on the
//! commands that it starts. So `cargo test` can run them as threads of one process.
//!
//! To run the tests of one file, run `cargo nextest run -p scippy-cli -E 'test(/^NAME::/)'`.

mod common;

mod check_new;
mod cli;
mod code_ignores;
mod complete;
mod conformance;
mod edges;
mod engines;
mod export_projection;
mod identity_scenarios;
mod metalayer;
mod notes;
mod override_chain;
mod publication;
mod query_golden;
mod status;
mod strict;
mod union_query;
