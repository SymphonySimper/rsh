{
  description = "A shell with a typed, Rust-like scripting language";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      package =
        pkgs:
        pkgs.rustPlatform.buildRustPackage {
          pname = "rsh";
          version = (lib.importTOML ./Cargo.toml).workspace.package.version;

          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./crates
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [
            "--package=rsh-run"
            "--package=rsh-shell"
          ];

          # Static as in the justfile, because loading shared libraries costs
          # time and memory. macOS has no static libraries of the system.
          env = lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            RUSTFLAGS = "-C target-feature=+crt-static -L native=${pkgs.glibc.static}/lib";
          };

          # Git runs the tests before a push, and some need a whole system.
          doCheck = false;

          meta = {
            description = "A shell with a typed, Rust-like scripting language";
            homepage = "https://github.com/SymphonySimper/rsh";
            license = lib.licenses.mit;
            mainProgram = "rsh";
            platforms = systems;
          };
        };
    in
    {
      packages = lib.genAttrs systems (system: {
        default = package nixpkgs.legacyPackages.${system};
      });
    };
}
