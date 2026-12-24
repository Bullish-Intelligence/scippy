//! One test program for the `scippy` command line. Each file of this folder is a module.
//!
//! One program links the workspace once, where one program for each file linked it about thirty
//! times. The tests start the `scippy` binary or call the library, and none of them sets a
//! variable or the current directory of the test process. A test sets variables on the
//! commands that it starts. So `cargo test` can run them as threads of one process.
//!
//! To run the tests of one file, run `cargo nextest run -p scippy-cli -E 'test(/^NAME::/)'`.

mod common;

mod admission;
mod build_threads;
mod cli;
mod complete;
mod conformance;
mod edges;
mod engines;
mod export_projection;
mod graph_cache;
mod graph_cache_default;
mod identity_scenarios;
mod identity_v2_migration;
mod input_loss;
mod limits;
mod memo_mixed;
mod memo_persist;
mod metalayer;
mod native_beside;
mod notes;
mod override_chain;
mod preparation;
mod project_root_only;
mod publication;
mod publish_incremental;
mod query_golden;
mod read_once;
mod root_reuse;
mod root_reuse_typescript;
mod roots_links_only;
mod status;
mod union_query;
