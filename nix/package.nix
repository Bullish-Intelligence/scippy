# Scippy as a Nix-built Rust package: the `scippy` command from the crate `scippy-cli`.
#
# The cargo dependencies come from `Cargo.lock`.
#
# The build does not run the test suite (`doCheck = false`). The tests call the `scip`
# command-line tool, index real projects, and need fixtures that are not in the source set.
# The repository gate (`testee verify`) runs them. The install check runs smoke
# commands instead.
#
# The build needs no extra native input. The tree-sitter grammars compile their C sources
# with the C compiler of the standard environment, and the lock file has no protoc crate.
# `.cargo/config.toml` and the `mold` linker are for development only. They are not in the source set.
{ lib
, rustPlatform
}:

let
  cargoToml = builtins.fromTOML (builtins.readFile ../Cargo.toml);
in
rustPlatform.buildRustPackage {
  pname = "scippy";
  version = cargoToml.workspace.package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../crates
      ../languages
      ../packs
      ../Cargo.toml
      ../Cargo.lock
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # Build the command only. The other workspace members are its dependencies.
  cargoBuildFlags = [ "--package" "scippy-cli" ];

  doCheck = false;

  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    export HOME=$TMPDIR
    $out/bin/scippy --version | grep -F "${cargoToml.workspace.package.version}"
    $out/bin/scippy metalayer export --help > /dev/null
    runHook postInstallCheck
  '';

  meta = {
    description = "A SCIP indexer and a metalayer for code and notes";
    homepage = "https://github.com/Bullish-Intelligence/scippy";
    mainProgram = "scippy";
  };
}
