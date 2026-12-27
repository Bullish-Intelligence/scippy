//! Helpers that every test of the `scippy` binary shares.

use std::process::Command;

#[path = "../../../../../test-support/copy_tree.rs"]
mod copy_tree;
pub use copy_tree::copy_tree;

/// A command for the `scippy` binary that never touches the cache of the user, and never reads
/// the settings of git of the user.
///
/// It points `XDG_CACHE_HOME` and `HOME` into the Cargo scratch folder, and names no global
/// ignore file.
pub fn scippy() -> Command {
    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut command = Command::new(env!("CARGO_BIN_EXE_scippy"));
    command
        .env("XDG_CACHE_HOME", scratch.join("xdg-cache"))
        .env("HOME", scratch.join("home"))
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    command
}

/// The exit code of `scippy index` for a run that finished with lost input or an inexact analysis.
#[allow(dead_code)]
pub const EXIT_INCOMPLETE: i32 = 3;

/// True when `scippy index` finished: exit 0 (complete) or exit 3 (incomplete). A test that
/// indexes a fixture with lost input as setup uses this. A test of the exit code asserts it.
#[allow(dead_code)]
pub fn finished(output: &std::process::Output) -> bool {
    matches!(output.status.code(), Some(0 | 3))
}
