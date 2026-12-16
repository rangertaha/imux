{
  description = "imux: an i3-style tiling terminal multiplexer";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      each = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
    in
    {
      packages = each (pkgs: rec {
        imux = pkgs.rustPlatform.buildRustPackage {
          pname = "imux";
          inherit version;
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          # imux and its Nushell plugin; the tests need live sessions.
          cargoBuildFlags = [
            "-p"
            "imux"
            "-p"
            "imux-nu"
          ];
          doCheck = false;
          # nixpkgs asks aws-lc-sys (QUIC's crypto, for the mesh) for a system
          # AWS-LC it doesn't provide (AWS_LC_SYS_USE_SYSTEM=1, set in its
          # own build): built from source instead, with cmake and perl
          # below. The target's variable is read before that one.
          env."AWS_LC_SYS_USE_SYSTEM_${
            builtins.replaceStrings [ "-" ] [ "_" ] pkgs.stdenv.hostPlatform.rust.rustcTarget
          }" = "0";
          nativeBuildInputs = [
            pkgs.cmake
            pkgs.perl
            pkgs.pkg-config
          ];
          # The store's SQLite: nixpkgs links the system's in place of the
          # copy sqlx bundles.
          buildInputs = [ pkgs.sqlite ];
          postInstall = ''
            install -Dm644 contrib/nvim/plugin/imux.lua $out/share/imux/nvim/plugin/imux.lua
            install -Dm644 contrib/systemd/imux@.service $out/lib/systemd/user/imux@.service
            substituteInPlace $out/lib/systemd/user/imux@.service \
              --replace-fail '%h/.local/bin/imux' "$out/bin/imux"
          '';
          meta = {
            description = "An i3-style tiling terminal multiplexer";
            homepage = "https://github.com/rangertaha/imux";
            license = pkgs.lib.licenses.gpl3Plus;
            mainProgram = "imux";
          };
        };
        default = imux;
      });
    };
}
