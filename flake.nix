{
  description = "A ready to go status bar for Wayland compositors";

  inputs = {
    crane.url = "github:ipetkov/crane";
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs = {
        nixpkgs.follows = "nixpkgs";
      };
    };
  };

  outputs =
    {
      crane,
      nixpkgs,
      rust-overlay,
      ...
    }:
    let
      forAllSystems = with nixpkgs; (lib.genAttrs lib.systems.flakeExposed);
      perSystem = forAllSystems (system: rec {
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs {
          inherit system overlays;
        };
        # Build with the pinned toolchain, not the rustc of the nixpkgs input.
        craneLib = (crane.mkLib pkgs).overrideToolchain (p: p.rust-bin.stable.latest.default);
        rustToolchain = pkgs.rust-bin.stable.latest;
        buildInputs = with pkgs; [
          rustToolchain.default
          rustPlatform.bindgenHook
          pkg-config
          libxkbcommon
          libGL
          pipewire
          libpulseaudio
          wayland
          vulkan-loader
          udev
        ];
        runtimeDependencies = with pkgs; [
          libpulseaudio
          wayland
          mesa
          vulkan-loader
          libGL
          libglvnd
        ];
        ldLibraryPath = pkgs.lib.makeLibraryPath runtimeDependencies;

        # Filter source to only include files needed by the Rust build
        # Excludes website/, docs/, screenshots/, etc. to avoid unnecessary rebuilds
        src =
          let
            assetsFilter = path: _type: builtins.match ".*assets/.*" path != null;
            i18nFilter =
              path: _type: builtins.match ".*(i18n\\.toml|i18n/.*)" path != null;
            srcFilter =
              path: type:
              (assetsFilter path type)
              || (i18nFilter path type)
              || (craneLib.filterCargoSources path type);
          in
          pkgs.lib.cleanSourceWith {
            src = ./.;
            filter = srcFilter;
          };

        # Shared build arguments for both deps and final build
        commonArgs = {
          inherit src;
          strictDeps = true;
          nativeBuildInputs = with pkgs; [
            makeWrapper
            pkg-config
            autoPatchelfHook # Add runtimeDependencies to rpath
          ];
          inherit buildInputs runtimeDependencies ldLibraryPath;
        };

        # Build only cargo dependencies — cached by Cargo.lock hash
        cargoArtifacts = craneLib.buildDepsOnly commonArgs;

        # Final build reuses cached dependency artifacts
        defaultPackage = craneLib.buildPackage (
          commonArgs
          // {
            inherit cargoArtifacts;
            postInstall = ''
              wrapProgram "$out/bin/ashell" --prefix LD_LIBRARY_PATH : "${ldLibraryPath}"
            '';
            meta.mainProgram = "ashell";
          }
        );

        devShell = pkgs.mkShell {
          inherit ldLibraryPath;
          buildInputs = buildInputs ++ [
            pkgs.rust-analyzer-unwrapped
            pkgs.nixfmt
          ];

          RUST_SRC_PATH = "${rustToolchain.rust-src}/lib/rustlib/src/rust/library";
          LD_LIBRARY_PATH = ldLibraryPath;
        };

        formatter = pkgs.nixfmt;
      });
    in
    {
      packages = forAllSystems (system: {
        default = perSystem.${system}.defaultPackage;
        deps = perSystem.${system}.cargoArtifacts;
      });
      devShells = forAllSystems (system: {
        default = perSystem.${system}.devShell;
      });
      formatter = forAllSystems (system: perSystem.${system}.formatter);
    };
}
