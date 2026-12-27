{ pkgs, lib, config, ... }:
let
  home = builtins.getEnv "HOME";
  # One sccache server per workspace root. A server reads SCCACHE_BASEDIRS once at start.
  # A shared server would keep the root of the first workspace that started it.
  # The port range is below the Linux ephemeral range (32768 to 60999),
  # and above the common service ports. Other programs may still hold a port in it.
  portMin = 10000;
  portSpan = 8000;
  port = portMin + lib.mod (lib.fromHexString (builtins.substring 0 4 (builtins.hashString "sha256" config.devenv.root))) portSpan;
  # sccache waits for ever when a program that is not sccache listens on its port.
  # This guard keeps the hashed port when no program listens on it, or when its sccache
  # server uses this root and this cache dir. Otherwise it tries the next port in the range.
  # After 16 busy ports it unsets RUSTC_WRAPPER and warns, so the build runs without sccache.
  sccacheGuard = ''
    sccache_listens() { (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }
    sccache_ours() {
      SCCACHE_SERVER_PORT=$1 ${pkgs.coreutils}/bin/timeout 2 ${pkgs.sccache}/bin/sccache --show-stats 2>/dev/null |
        ${pkgs.gawk}/bin/awk -v root="$SCCACHE_BASEDIRS" -v dir="$SCCACHE_DIR" '
          /^Base directories/ { sub(/^Base directories +/, ""); sub(/\/$/, ""); base = ($0 == root) }
          /^Cache location/ { loc = index($0, "\"" dir "\"") > 0 }
          END { exit !(base && loc) }'
    }
    sccache_guard() {
      [ -n "$RUSTC_WRAPPER" ] || return 0
      local start=$SCCACHE_SERVER_PORT i cand
      for i in $(seq 0 15); do
        cand=$(( ${toString portMin} + (start - ${toString portMin} + i) % ${toString portSpan} ))
        if ! sccache_listens "$cand" || sccache_ours "$cand"; then
          export SCCACHE_SERVER_PORT=$cand
          return 0
        fi
      done
      echo "warning: 16 sccache ports are busy from $start. Building without sccache." >&2
      unset RUSTC_WRAPPER
    }
    sccache_guard
  '';
  # sccache hashes every CARGO_* variable. These two hold a path in the checkout, so no checkout
  # would reuse the Rust results of another one. rustc does not read them.
  # The name stays `sccache`: the cc crate then uses it for C code too.
  sccacheWrapper = pkgs.writeShellScriptBin "sccache" ''
    exec ${pkgs.coreutils}/bin/env -u CARGO_INSTALL_ROOT -u CARGO_TARGET_DIR ${pkgs.sccache}/bin/sccache "$@"
  '';
in
{
  packages = [
    pkgs.git
    pkgs.cargo-nextest
    pkgs.sccache
    # The tests call the scip CLI.
    pkgs.scip
  ];
  languages.rust.enable = true;
  enterShell = sccacheGuard;

  # sccache shares compiled external crates and C code between checkouts.
  # Without it, each new workspace and each Testee slot builds them cold.
  # A registry crate compiles in `~/.cargo/registry`, so every workspace shares its result.
  # SCCACHE_BASEDIRS strips the workspace root for C code only.
  # devenv.root is the root of the workspace that runs this devenv.
  # sccache does not cache bin, proc-macro, or incremental crates.
  assertions = [
    {
      assertion = home != "";
      message = "HOME is empty, so SCCACHE_DIR has no safe path.";
    }
  ];
  env = {
    RUSTC_WRAPPER = "${sccacheWrapper}/bin/sccache";
    SCCACHE_DIR = "${home}/.local/state/sccache/scippy";
    SCCACHE_CACHE_SIZE = "20G";
    SCCACHE_BASEDIRS = config.devenv.root;
    SCCACHE_SERVER_PORT = toString port;
  };

  # Testee runs the standard tasks (check:*, test:*).
  # Every task declares `input.testee`, so Testee can reuse a verdict
  # when a commit changes none of the task inputs.
  # Run `testee doctor` after any edit to this table.
  # `scripts/verify.sh` runs `testee verify --profile quick` for the edit loop.
  # `test:full` runs the fast set. Slow tests carry `#[ignore = "slow: ..."]`.
  # `opt:slow` runs them. It runs only on explicit request, and it does not count for GREEN.
  # `opt:slow` also holds the performance and load-sensitive tests: `#[ignore = "perf: ..."]`.
  # A test that asserts on time, speed, or resource use never joins the default set.
  # Testee runs `git clean -ffdx -e .devenv` in its slot, which deletes `target/`.
  # Each Cargo task sets `CARGO_TARGET_DIR` under `.devenv/`, so the build stays warm.
  # Every Cargo task uses the `dev` profile, so the tasks share one set of compiled dependencies.
  tasks =
    let
      # Files that no check or test task reads.
      # Tests mention scripts/ and README.md only in comments and temporary files.
      unread = [
        "README.md"
        "AGENTS.md"
        "CLAUDE.md"
        ".gitignore"
        "scripts/**"
        "flake.nix"
        "flake.lock"
        "nix/**"
      ];
      # Keep the Cargo target dir under `.devenv/`. The slot clean keeps that path.
      cargoEnv = ''
        ${sccacheGuard}
        export CARGO_TARGET_DIR="''${DEVENV_STATE:?DEVENV_STATE is not set}/cargo-target"
      '';
      # A Testee timeout is a hang guard: it is about twice the worst measured time.
      # Measured 2026-11-16 from Testee run records since the fast gate (7b9e484):
      # lint 250 s under load (64 s cold slot, warm sccache, load ~10), format 7 s,
      # types and quick take the lint cold-slot time (warm runs took 5 s and 45 s),
      # test:full 387 s, bench:identity 302 s.
      # opt:slow: 44 s and 66 s since the e2e fixture cache (90fd8c1), was 753 s before it.
      # Twice that is 133 s. A cold slot build of the gate profile (b1e8d9b) takes 260 to 400 s
      # at load, and the task builds first. Limit 600 s = 400 s build + 66 s run + margin.
      # Updated 2026-11-16.
      # A timeout must not trip under the normal shared-host load (15 to 45 on 8 cores).
      # Raised 2026-12-23: at load 50 to 60, a cold gate build took 28 min, and one test file
      # with 9 tests took 16 min. The limits stop a hang only. They say nothing about speed.
      # When a measured time changes, update the limit and this comment.
      # Put benchmarks in an opt-in `bench:*` task, never in a check or test task.
      # Run one with `testee verify bench:<name>`. Its verdict never counts toward green.
      timeoutFormat = 600;
      timeoutCompile = 3600;
      timeoutFull = 10800;
      # The memo tests of the slow set add about 15 min on a quiet host: rich 150 s, mypy 10 min.
      timeoutSlow = 1800;
      timeoutBench = 600;
      # The tests call the scip CLI. Make them fail, not skip, when it is missing.
      scipEnv = ''
        export SCIPPY_REQUIRE_SCIP=1
      '';
    in
    {
      "check:format" = {
        exec = "cargo fmt --check";
        input.testee.ignores = unread;
        input.testee.timeout_s = timeoutFormat;
      };

      "check:lint" = {
        exec = ''
          ${cargoEnv}
          cargo clippy --workspace --all-targets -- -D warnings
        '';
        input.testee.ignores = unread;
        input.testee.timeout_s = timeoutCompile;
      };

      "check:types" = {
        exec = ''
          ${cargoEnv}
          cargo check --workspace --all-targets
        '';
        input.testee.ignores = unread;
        input.testee.timeout_s = timeoutCompile;
      };

      "test:quick" = {
        exec = ''
          ${cargoEnv}
          ${scipEnv}
          cargo test --workspace --lib
        '';
        input.testee.ignores = unread;
        input.testee.timeout_s = timeoutCompile;
      };

      # The fast set: every test that has no `#[ignore]`. It is the required gate.
      # `cargo test` skips the ignored tests. `opt:slow` runs them.
      # It runs the tests of one program in one process. Nextest starts a process for each test, and
      # each process loads the packs again: 451 s of processor time, and 212 s here (2026-12-26).
      "test:full" = {
        exec = ''
          ${cargoEnv}
          ${scipEnv}
          cargo test --workspace --no-fail-fast
        '';
        input.testee.ignores = unread;
        input.testee.timeout_s = timeoutFull;
      };

      # The slow set: the ignored tests, with the performance and load-sensitive ones.
      # The tests in a module `open` state what the engine does not do yet. They fail, so no task
      # runs them. Doctests have no ignored test.
      # It runs only on explicit request. No lane verify step runs it.
      "opt:slow" = {
        exec = ''
          ${cargoEnv}
          ${scipEnv}
          cargo nextest run --workspace --profile ci --run-ignored only -E 'not test(/^open::/)'
        '';
        input.testee.ignores = unread;
        input.testee.timeout_s = timeoutSlow;
      };

      # Optional: build the Nix package and run its smoke commands. It is not a required gate.
      # Run it when a Nix file, `Cargo.toml`, or `Cargo.lock` changes.
      # A cold build takes about 3 minutes at normal load (measured 2026-11-29).
      # The limit is a hang guard that also covers the fetch of the fork and the crates.
      "opt:nix-build" = {
        exec = ''
          set -e
          nix build .#default --no-link --print-build-logs
        '';
        input.testee.reads = [
          "flake.nix"
          "flake.lock"
          "nix/**"
          "Cargo.toml"
          "Cargo.lock"
          "crates/**"
          "languages/**"
          "packs/**"
        ];
        input.testee.timeout_s = 1200;
      };

      # Opt-in benchmark. It is not a check or a test. Run it with `testee verify bench:identity`.
      "bench:identity" = {
        exec = ''
          ${cargoEnv}
          export PATH="${pkgs.python3}/bin:$PATH"
          scripts/identity-eval.sh overhead
        '';
        input.testee.ignores = unread;
        input.testee.timeout_s = timeoutBench;
      };
    };
}
