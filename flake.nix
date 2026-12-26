{
  description = "wmp-viz development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rea-flake = {
      url = "github:Fractal-Tess/rea-flake";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rea-flake,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      # Loaded with dlopen by winit (the desktop app's window): Wayland first, X11 as fallback;
      # and by wgpu (its GPU presentation): the Vulkan loader, or OpenGL/EGL.
      appRuntimeLibs =
        pkgs: with pkgs; [
          vulkan-loader
          libGL
          wayland
          libxkbcommon
          libx11
          libxcursor
          libxrandr
          libxi
        ];
    in
    {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            rea-flake.packages.${pkgs.stdenv.hostPlatform.system}.rea
            pkgs.jdk25
            # llvm-pdbutil / llvm-undname for tools/pdb2names.py
            pkgs.llvm
            pkgs.python3
            # i686-w64-mingw32-gcc, for the reference harness that loads the original DLLs
            pkgs.pkgsCross.mingw-msvcrt-i686.buildPackages.gcc
            # The Rust port. nixpkgs' rustc ships the wasm32-unknown-unknown std;
            # lld links it.
            pkgs.rustc
            pkgs.cargo
            pkgs.clippy
            pkgs.rustfmt
            pkgs.rust-analyzer
            pkgs.lld
            # The desktop app (crates/wmpvis-app): cpal always builds its ALSA backend.
            pkgs.pkg-config
            pkgs.alsa-lib
          ]
          ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isx86_64 [
            # Runs the 32-bit reference harness (WoW64 mode, no 32-bit host libs needed)
            pkgs.wineWow64Packages.stable
          ];

          # REA's Ghidra provider requires a JDK 25+.
          JAVA_HOME = "${pkgs.jdk25}/lib/openjdk";

          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (appRuntimeLibs pkgs);

          shellHook = ''
            # Persist REA/Ghidra analysis edits (renames, comments) between sessions.
            export REA_GHIDRA_CHECKPOINT_DIR="$PWD/.rea/ghidra"
            mkdir -p -m 700 "$REA_GHIDRA_CHECKPOINT_DIR"
            # Keep the Wine prefix inside the project.
            export WINEPREFIX="$PWD/.wine"
            export WINEDEBUG=-all
          '';
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
