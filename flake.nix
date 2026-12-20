{
  description = "Scippy: a SCIP indexer and a metalayer for code, built from Stack Graphs.";

  # The development environment is driven by `devenv.yaml`. It is not restated as a
  # `devShells` output. This flake carries the package and the check only.
  #
  # Outputs:
  #   packages.default / packages.scippy   the `scippy` command
  #   checks.scippy                        the package build and its smoke command
  #
  # The nixpkgs input is a rev that carries rustc 1.98.1. The workspace declares
  # `rust-version = 1.88` (edition 2024 needs 1.85, let chains need 1.88).
  # A consumer nixpkgs must carry rustc 1.88 or newer.
  # A consumer can follow its own nixpkgs: `inputs.scippy.inputs.nixpkgs.follows = "nixpkgs"`.
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/e7439b6b14ad3cc35d05608ebca9bce01a25f5f8";
  };

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      packageFor = pkgs: pkgs.callPackage ./nix/package.nix { };
    in
    {
      packages = forAllSystems (system:
        let
          scippy = packageFor (import nixpkgs { inherit system; });
        in
        {
          inherit scippy;
          default = scippy;
        });

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.scippy}/bin/scippy";
        };
      });

      checks = forAllSystems (system: {
        # The package build is the check: installCheckPhase runs the smoke commands.
        scippy = self.packages.${system}.scippy;
      });
    };
}
