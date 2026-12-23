{
  description = "Claudette — cross-platform desktop orchestrator for parallel Claude Code agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";

    devshell.url = "github:numtide/devshell";
    devshell.inputs.nixpkgs.follows = "nixpkgs";

    treefmt-nix.url = "github:numtide/treefmt-nix";
    treefmt-nix.inputs.nixpkgs.follows = "nixpkgs";

    fenix.url = "github:nix-community/fenix";
    fenix.inputs.nixpkgs.follows = "nixpkgs";

    crane.url = "github:ipetkov/crane";

    # Ghostty's VT library is src-egui's terminal. libghostty-vt-sys fetches
    # this commit itself outside the sandbox; keep the two in step (its
    # `GHOSTTY_COMMIT`, when the libghostty-vt crate is bumped).
    ghostty-src = {
      url = "github:ghostty-org/ghostty/a887df42c56f6de86c0fe6da9c4eeca37931e083";
      flake = false;
    };
  };

  outputs =
    inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [
        inputs.devshell.flakeModule
        inputs.treefmt-nix.flakeModule
      ];

      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      perSystem =
        {
          pkgs,
          system,
          lib,
          ...
        }:
        let
          fenixPkgs = inputs.fenix.packages.${system};
          rustToolchain = fenixPkgs.combine [
            fenixPkgs.latest.cargo
            fenixPkgs.latest.clippy
            fenixPkgs.latest.llvm-tools-preview
            fenixPkgs.latest.rust-src
            fenixPkgs.latest.rustc
            fenixPkgs.latest.rustfmt
            # Windows MSVC cross-compile targets (consumed via cargo-xwin in
            # the devshell). aarch64 is the priority per project plan;
            # x86_64 included so both Windows architectures are available.
            # rust-std ships the Windows stdlib binaries; the MS CRT and
            # Windows SDK headers are fetched on demand by cargo-xwin.
            fenixPkgs.targets.aarch64-pc-windows-msvc.latest.rust-std
            fenixPkgs.targets.x86_64-pc-windows-msvc.latest.rust-std
          ];

          craneLib = (inputs.crane.mkLib pkgs).overrideToolchain rustToolchain;

          # Version from workspace Cargo.toml — single source of truth
          crateInfo = craneLib.crateNameFromCargoToml { cargoToml = ./Cargo.toml; };
          inherit (crateInfo) version;

          commonMeta = {
            homepage = "https://github.com/utensils/Claudette";
            license = lib.licenses.mit;
            platforms = [
              "x86_64-linux"
              "aarch64-linux"
              "aarch64-darwin"
            ];
          };

          # The documents' block kit, the one piece of web code the app ships:
          # a FOD with network access for bun install + vite build. $out holds
          # blocks.js (embedded into the binary) and mermaid.min.js (shipped
          # beside it). Update the hash when kit/ or the files it reads change:
          #   nix build .#block-kit 2>&1 | grep 'got:' | awk '{print $2}'
          block-kit = pkgs.stdenvNoCC.mkDerivation {
            pname = "claudette-block-kit";
            inherit version;
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./kit
                ./assets/ui
                ./src/documents/guide
              ];
            };

            # nodejs resolves the `#!/usr/bin/env node` shebangs bun installs:
            # the Linux sandbox has no /usr/bin/env.
            nativeBuildInputs = [
              pkgs.bun
              pkgs.nodejs
            ];

            outputHashMode = "recursive";
            outputHashAlgo = "sha256";
            outputHash = "sha256-GH6U6I+cyeFicvpxqNN+GrVGGv2qIY0pap5wiltuz2k=";

            buildPhase = ''
              export HOME=$TMPDIR
              cd kit
              bun install --frozen-lockfile
              patchShebangs node_modules
              bun run build
            '';

            installPhase = ''
              mkdir -p $out
              cp dist/blocks.js node_modules/mermaid/dist/mermaid.min.js $out/
            '';
          };

          # Cargo-only source: Cargo.toml, Cargo.lock, and *.rs files.
          # Used by buildDepsOnly so UI/asset changes don't rebuild deps.
          cargoSrc = craneLib.cleanCargoSource ./.;

          # Full source: Cargo files + assets (locales, theme, icons) + what
          # src-egui and the core embed with include_str! / include_bytes!
          # (plugins, src-egui's own assets and fixtures, migrations), and the
          # patched crates whole (eframe embeds an icon).
          src = lib.cleanSourceWith {
            src = ./.;
            filter =
              path: type:
              (craneLib.filterCargoSources path type)
              || (builtins.match ".*assets(/.*)?" path != null)
              || (builtins.match ".*plugins(/.*)?" path != null)
              || (builtins.match ".*/vendor(/.*)?" path != null)
              || (builtins.match ".*/src(-egui)?(/.*)?" path != null);
          };

          # Platform-specific build dependencies
          darwinBuildInputs = lib.optionals pkgs.stdenv.isDarwin [
            pkgs.apple-sdk_15
            pkgs.libiconv
          ];

          # Wrapper around `clang` that rewrites the MSVC-style `/imsvc`
          # include flag to the GNU-driver-compatible `-isystem` form.
          #
          # cargo-xwin's default (and correct-for-STL) mode is clang-cl: it
          # injects `/imsvc <path>` pairs into CFLAGS_<target> so that clang-cl
          # sees the MSVC CRT + SDK + C++ STL under xwin/crt/include (which
          # actually contains <iterator>, <vector>, ... — the alternative
          # "sysroot" mode ships a sysroot whose include/c++/stl/ directory
          # is empty on aarch64, so clang-cl mode is the only workable one).
          #
          # The snag: `ring`'s build script compiles Windows ARM64 `.S`
          # assembly by invoking `clang` directly (not clang-cl, because
          # clang-cl doesn't parse GAS syntax). The GNU-driver `clang` then
          # rejects `/imsvc` (treated as a filename) and also rejects
          # `-imsvc` (clang-cl-only spelling). The only spelling accepted by
          # both drivers is `-isystem`, which carries the same semantics we
          # need here (mark the directory as a system header root, suppress
          # diagnostics from headers within it).
          #
          # Wrapping `clang` specifically (not clang-cl, not clang++) is
          # sufficient because that is the exact binary ring shells out to
          # for the .S pregenerated files.
          clangXwinShim = pkgs.writeShellScriptBin "clang" ''
            args=()
            for arg in "$@"; do
              case "$arg" in
                /imsvc) args+=("-isystem") ;;
                *) args+=("$arg") ;;
              esac
            done
            exec ${pkgs.llvmPackages.clang-unwrapped}/bin/clang "''${args[@]}"
          '';

          # Zig for libghostty-vt-sys (src-egui's terminal), which builds
          # Ghostty's VT library from source. Ghostty needs Zig >= 0.15.2.
          #
          # On darwin, Zig finds libc through `xcrun --sdk macosx
          # --show-sdk-path`. The macOS 27 SDK's libSystem.tbd lists only
          # arm64e slices, so Zig 0.15.2 (which targets plain arm64) resolves
          # no libc symbols and even the build runner fails to link. Pointing
          # DEVELOPER_DIR at nixpkgs' 15.x SDK for Zig alone fixes that
          # without touching the Apple clang that links the Rust binaries.
          zigForGhostty =
            if pkgs.stdenv.isDarwin then
              pkgs.writeShellScriptBin "zig" ''
                export DEVELOPER_DIR=${pkgs.apple-sdk_15}
                exec ${pkgs.zig_0_15}/bin/zig "$@"
              ''
            else
              pkgs.zig_0_15;

          # Linux native deps: what the build links (alsa for the voice worker)
          # and what winit, glow and the dialogs load at run time.
          linuxBuildInputs = lib.optionals pkgs.stdenv.isLinux [
            # libstdc++: libghostty-vt links it.
            pkgs.stdenv.cc.cc.lib
            pkgs.alsa-lib
            pkgs.openssl
            pkgs.zlib
            pkgs.fontconfig
            pkgs.libGL
            pkgs.libxkbcommon
            pkgs.wayland
            pkgs.libx11
            pkgs.libxcursor
            pkgs.libxi
            pkgs.libxrandr
            pkgs.libxcb
          ];

          # EGL drivers in the order glvnd tries them: the system's, then Mesa
          # from this flake. A system newer than the flake has a Mesa that
          # needs a newer glibc than ours and does not load.
          eglVendorDirs = lib.concatStringsSep ":" [
            "/run/opengl-driver/share/glvnd/egl_vendor.d"
            "/etc/glvnd/egl_vendor.d"
            "/usr/share/glvnd/egl_vendor.d"
            "${pkgs.mesa}/share/glvnd/egl_vendor.d"
          ];

          commonCraneArgs = {
            inherit src;

            strictDeps = true;

            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.cmake
              pkgs.perl
            ];

            buildInputs = darwinBuildInputs ++ linuxBuildInputs;

            # Sane deployment target — nixpkgs-unstable stdenv defaults to the
            # SDK version (26.x) which aws-lc-sys rejects.
            env = lib.optionalAttrs pkgs.stdenv.isDarwin {
              MACOSX_DEPLOYMENT_TARGET = "11.0";
            };
          };

          # Cargo deps of the server and CLI — cached separately from source
          # changes. Uses cargoSrc so asset edits don't invalidate the cache.
          cargoArtifacts = craneLib.buildDepsOnly (
            commonCraneArgs
            // {
              src = cargoSrc;
              cargoExtraArgs = "-p claudette -p claudette-server -p claudette-cli";
            }
          );

          # The desktop app (src-egui/), its CLI and voice worker. Linux only:
          # the macOS build compiles Swift bridges with `swiftc`, which the
          # sandbox lacks (use scripts/package-egui-macos.sh there).
          claudette = craneLib.mkCargoDerivation (
            commonCraneArgs
            // {
              pname = "claudette";
              inherit version;
              cargoArtifacts = null;

              nativeBuildInputs = commonCraneArgs.nativeBuildInputs ++ [
                zigForGhostty
                pkgs.makeWrapper
                pkgs.autoPatchelfHook
                # Panic messages name source files; without these the package
                # pulls in the compiler and every crate's source.
                craneLib.removeReferencesToRustToolchainHook
                craneLib.removeReferencesToVendoredSourcesHook
              ];
              # Lets autoPatchelfHook find libstdc++ and ALSA.
              buildInputs = linuxBuildInputs;
              # winit and glow load these with dlopen. In the binary's rpath
              # rather than LD_LIBRARY_PATH, which terminals and agents would
              # inherit.
              runtimeDependencies = linuxBuildInputs;
              # Zig is only for libghostty-vt: keep its hook out of the phases.
              dontUseZigConfigure = true;
              dontUseZigBuild = true;
              dontUseZigCheck = true;
              dontUseZigInstall = true;
              dontUseCmakeConfigure = true;

              env = {
                GHOSTTY_SOURCE_DIR = "${inputs.ghostty-src}";
                # Ghostty's own Zig dependencies, fetched by Nix.
                GHOSTTY_ZIG_SYSTEM_DIR = "${pkgs.callPackage "${inputs.ghostty-src}/build.zig.zon.nix" {
                  zig_0_15 = pkgs.zig_0_15;
                }}";
                CLAUDETTE_EGUI_REQUIRE_KIT = "1";
              };

              preBuild = ''
                mkdir -p kit/dist
                cp ${block-kit}/blocks.js kit/dist/
              '';

              # Separate builds: one invocation would unify dependency features.
              buildPhaseCargoCommand = ''
                cargo build --profile release-egui -p claudette-egui
                cargo build --profile release-egui -p claudette-egui --bin claudette-voice --features voice-worker
                cargo build --profile release-egui -p claudette-cli
              '';

              installPhaseCommand = ''
                install -Dm755 target/release-egui/claudette-egui $out/bin/claudette-app
                install -Dm755 target/release-egui/claudette-voice $out/bin/claudette-voice
                install -Dm755 target/release-egui/claudette $out/bin/claudette
                for size in 32x32 128x128; do
                  install -Dm644 src-egui/assets/packaging/$size.png \
                    $out/share/icons/hicolor/$size/apps/claudette-app.png
                done
                install -d $out/share/applications
                printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=Claudette' \
                  'Exec=claudette-app' 'Icon=claudette-app' 'StartupWMClass=Claudette' \
                  'Categories=Development;' > $out/share/applications/Claudette.desktop
                wrapProgram $out/bin/claudette-app \
                  --set-default __EGL_VENDOR_LIBRARY_DIRS ${eglVendorDirs} \
                  --suffix PATH : ${lib.makeBinPath [ pkgs.fontconfig.bin ]}
              '';
              doInstallCargoArtifacts = false;

              meta = commonMeta // {
                description = "Cross-platform desktop orchestrator for parallel Claude Code agents";
                platforms = lib.platforms.linux;
                mainProgram = "claudette-app";
              };
            }
          );

          # Headless server binary — version from src-server/Cargo.toml
          serverInfo = craneLib.crateNameFromCargoToml { cargoToml = ./src-server/Cargo.toml; };

          claudette-server = craneLib.buildPackage (
            commonCraneArgs
            // {
              inherit cargoArtifacts;
              pname = serverInfo.pname;
              version = serverInfo.version;
              cargoExtraArgs = "-p claudette-server";

              # Luau links libstdc++: put it in the binary's rpath, and on the
              # path of the tests, which run before that.
              nativeBuildInputs =
                commonCraneArgs.nativeBuildInputs ++ lib.optional pkgs.stdenv.isLinux pkgs.autoPatchelfHook;
              nativeCheckInputs = [ pkgs.git ];
              preCheck = lib.optionalString pkgs.stdenv.isLinux ''
                export LD_LIBRARY_PATH=${lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib ]}
              '';

              meta = commonMeta // {
                description = "Headless Claudette backend for remote access";
                mainProgram = "claudette-server";
              };
            }
          );
        in
        {
          # -- Packages ----------------------------------------------------------
          packages = {
            default = if pkgs.stdenv.isLinux then claudette else claudette-server;
            inherit claudette-server block-kit;
          }
          // lib.optionalAttrs pkgs.stdenv.isLinux {
            inherit claudette;
          };

          # -- Checks ------------------------------------------------------------
          # `claudette` is Linux only (see above).
          checks = {
            inherit claudette-server;
          }
          // lib.optionalAttrs pkgs.stdenv.isLinux {
            inherit claudette;
          }
          // {
            clippy = craneLib.cargoClippy (
              commonCraneArgs
              // {
                inherit cargoArtifacts;
                # The app needs Zig and Ghostty: `make lint-egui`, and CI.
                cargoClippyExtraArgs = "-p claudette -p claudette-server -p claudette-cli --all-targets -- -D warnings";
              }
            );

            fmt = craneLib.cargoFmt { inherit src; };
          };

          # -- Dev shell ---------------------------------------------------------
          devshells.default = {
            name = "claudette";

            packages = [
              rustToolchain
              pkgs.bun
              pkgs.cargo-tauri
              pkgs.pkg-config
              pkgs.cmake
              pkgs.perl
              pkgs.cargo-llvm-cov
              pkgs.gnumake
              # libghostty-vt-sys (src-egui terminal); see zigForGhostty.
              zigForGhostty
              # Windows cross-compile toolchain. cargo-xwin shells out to
              # clang-cl (the MSVC-compatible driver) and llvm-lib / llvm-ar
              # as the archiver; rust-lld is bundled with the fenix rustc
              # above, so no separate lld package is needed.
              #
              # clangXwinShim wraps plain `clang` (see its definition above)
              # to rewrite `/imsvc` → `-isystem`; `lib.hiPrio` lets it win the
              # buildEnv symlink conflict over clang-unwrapped's own
              # `bin/clang`, while clang-unwrapped's other binaries
              # (clang-cl, clang++, ...) pass through unchanged.
              #
              # We intentionally use clang-unwrapped rather than
              # llvmPackages.clang: the cc-wrapper variant only exposes the
              # `clang` / `clang++` entry points and hides the `clang-cl`
              # symlink that cargo-xwin looks up on PATH. llvmPackages.llvm
              # gives the raw LLVM binaries (llvm-lib, llvm-ar, llvm-rc);
              # we avoid llvmPackages.bintools because its wrapper symlinks
              # (`strip`, `ar`, ...) collide with same-named symlinks
              # elsewhere in the devshell's buildEnv.
              pkgs.cargo-xwin
              (lib.hiPrio clangXwinShim)
              pkgs.llvmPackages.clang-unwrapped
              pkgs.llvmPackages.llvm
              # aws-win-spinup / aws-win-destroy helpers shell out to these.
              # Pinning them here means teammates on plain Darwin don't need
              # a system awscli/openssl install for the devshell to work.
              # openssl is used by aws-win-spinup for random password
              # generation; awscli2 drives the EC2 API calls.
              pkgs.awscli2
              pkgs.openssl
              # Community registry signing — minisign is the canonical C
              # impl, rsign2 (binary name `rsign`) is the pure-Rust signer.
              # Either signs/verifies the same on-wire format. Used by
              # claudette-community CI to sign registry.json; mirrored
              # into the devshell so maintainers can re-sign locally
              # when bootstrapping a new key or auditing a published sig.
              pkgs.minisign
              pkgs.rsign2
            ]
            ++ darwinBuildInputs
            ++ linuxBuildInputs
            ++ lib.optionals pkgs.stdenv.isLinux [
              # Anchor cc / ld / binutils to THIS flake's nixpkgs revision.
              # Without this, the devshell picks up whatever system cc is on
              # the user's PATH — on NixOS that's often an older-channel
              # glibc, which then mismatches this flake's libraries and fails
              # at dynlink time with "version `GLIBC_2.XX' not found".
              pkgs.stdenv.cc
              pkgs.fontconfig.bin
            ];

            env = [
              {
                name = "RUST_SRC_PATH";
                value = "${fenixPkgs.latest.rust-src}/lib/rustlib/src/rust/library";
              }
              {
                # cargo-xwin downloads the Microsoft CRT + Windows SDK
                # headers on first Windows cross-build. Setting this to "1"
                # signals acceptance of the Microsoft Software License Terms
                # (https://go.microsoft.com/fwlink/?LinkID=2109288) so the
                # download is non-interactive. The cache lives under
                # ~/.cache/cargo-xwin/xwin and is reused across builds.
                name = "XWIN_ACCEPT_LICENSE";
                value = "1";
              }
            ]
            ++ lib.optionals pkgs.stdenv.isLinux [
              {
                # numtide/devshell doesn't run nixpkgs' pkg-config setup hook,
                # so build PKG_CONFIG_PATH by hand from linuxBuildInputs.
                name = "PKG_CONFIG_PATH";
                value = lib.makeSearchPath "lib/pkgconfig" (map lib.getDev linuxBuildInputs);
              }
              {
                # winit and glow dlopen X11, Wayland and GL at run time.
                name = "LD_LIBRARY_PATH";
                value = lib.makeLibraryPath linuxBuildInputs;
              }
              {
                name = "__EGL_VENDOR_LIBRARY_DIRS";
                value = eglVendorDirs;
              }
              {
                # devshell skips the cc-wrapper setup hook that would add every
                # buildInput to the linker search path.
                name = "RUSTFLAGS";
                value = lib.concatStringsSep " " (map (p: "-L${lib.getLib p}/lib") linuxBuildInputs);
              }
            ]
            ++ lib.optionals pkgs.stdenv.isDarwin [
              {
                # Use Apple's native clang — Nix's CC wrapper has SDK version
                # mismatches (e.g. -mmacosx-version-min=26.4) that break aws-lc-sys
                name = "CC";
                value = "/usr/bin/cc";
              }
              {
                # Pin the C++ compiler to Apple's clang++ too. Without this
                # override, `cc-rs` (used by mlua-sys to build Luau and by
                # libsqlite3-sys/objc2 for their C++ shims) resolves `c++`
                # from PATH. On a nix-darwin system that's typically a
                # /run/current-system/sw/bin/c++ symlink into the GCC
                # wrapper, which compiles against libstdc++ (producing
                # `std::__cxx11::...` and `std::__glibcxx_assert_fail`
                # references). The final link uses Apple clang which pulls
                # in libc++ (`std::__1::...`), so the libstdc++ symbols go
                # undefined. Forcing CXX to Apple's clang++ keeps the
                # whole toolchain on libc++.
                name = "CXX";
                value = "/usr/bin/c++";
              }
              {
                # `cc-rs` reads the HOST_ variants for build-script-side
                # compilation. Set them too so build scripts (e.g. tauri
                # codegen, proc macros that shell out) don't fall back to
                # the nix-darwin GCC wrapper either.
                name = "HOST_CC";
                value = "/usr/bin/cc";
              }
              {
                name = "HOST_CXX";
                value = "/usr/bin/c++";
              }
              {
                name = "CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER";
                value = "/usr/bin/cc";
              }
              {
                name = "CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER";
                value = "/usr/bin/cc";
              }
              {
                # Clear system CFLAGS that leak through direnv from nix-darwin
                name = "CFLAGS";
                value = "";
              }
              {
                name = "CXXFLAGS";
                value = "";
              }
            ];

            commands = [
              {
                name = "dev";
                # `"$@"` forwards flags like --new / --clone / --clean / --help to the script.
                # Without it the wrapper silently swallows args, so
                # `dev --help` falls through to a no-arg launch.
                command = ''exec ./scripts/dev.sh "$@"'';
                help = "Build and run the app in debug, with the automation server on a free port (try `dev --help`)";
                category = "development";
              }
              {
                name = "docs-dev";
                command = ''exec make -C "$PRJ_ROOT" docs-dev'';
                help = "Start the docs site (Astro/Starlight) in dev mode with hot-reload (default http://localhost:4321)";
                category = "documentation";
              }
              {
                name = "build-app";
                command = ''
                  if [ "$(uname -s)" = Darwin ]; then
                    exec "$PRJ_ROOT/scripts/package-egui-macos.sh" "$@"
                  fi
                  exec "$PRJ_ROOT/scripts/package-egui-linux.sh" "$@"
                '';
                help = "Build the release package (.app + .dmg / .deb)";
                category = "development";
              }
              {
                name = "claudette";
                command = ''exec cargo run --quiet -p claudette-cli --bin claudette -- "$@"'';
                help = "Run the claudette CLI against the running GUI (e.g. `claudette ws list`, `claudette pr list`)";
                category = "development";
              }
              {
                name = "check";
                command = ''exec make -C "$PRJ_ROOT" lint typecheck'';
                help = "Run clippy (core crates and the app) and type-check the block kit (`make lint typecheck`)";
                category = "quality";
              }
              {
                name = "fmt";
                command = ''exec make -C "$PRJ_ROOT" fmt'';
                help = "Format Rust (`make fmt`)";
                category = "quality";
              }
              {
                name = "run-tests";
                command = ''exec make -C "$PRJ_ROOT" test-rust test-egui T="$*"'';
                help = "Run Rust tests for the core crates and the app; args filter by name (`make test-rust test-egui`)";
                category = "quality";
              }
              {
                name = "window-restore-matrix";
                command = ''exec "$PRJ_ROOT/scripts/window-restore-matrix.sh" "$@"'';
                help = "macOS: move/resize Claudette across every monitor and verify window restore after restart";
                category = "quality";
              }
              # Windows cross-build + deploy + AWS ephemeral-host helpers.
              # All bodies live in ./scripts/ — the devshell commands are
              # thin wrappers so flake.nix doesn't carry hundreds of lines
              # of bash-in-nix-strings. See scripts/*.sh for the logic and
              # scripts/_aws-common.sh for the shared helpers (profile/
              # region defaults, state dir under $PRJ_ROOT/.claudette/,
              # instance discovery).
              {
                name = "build-win-arm64";
                command = ''exec "$PRJ_ROOT/scripts/build-win.sh" arm64 "$@"'';
                help = "Cross-compile the app for aarch64-pc-windows-msvc (Windows on ARM)";
                category = "windows";
              }
              {
                name = "deploy-win-arm64";
                command = ''exec "$PRJ_ROOT/scripts/deploy-win.sh" arm64 "$@"'';
                help = "Build + deploy aarch64-pc-windows-msvc exe to the test VM (overridable via CLAUDETTE_WIN_HOST / CLAUDETTE_WIN_REMOTE_PATH)";
                category = "windows";
              }
              {
                name = "build-win-x64";
                command = ''exec "$PRJ_ROOT/scripts/build-win.sh" x64 "$@"'';
                help = "Cross-compile the app for x86_64-pc-windows-msvc";
                category = "windows";
              }
              {
                name = "deploy-win-x64";
                command = ''exec "$PRJ_ROOT/scripts/deploy-win.sh" x64 "$@"'';
                help = "Build + deploy x86_64-pc-windows-msvc exe (auto-discovers aws-win-spinup instance, or override via CLAUDETTE_WIN_HOST)";
                category = "windows";
              }
              {
                name = "aws-win-spinup";
                command = ''exec "$PRJ_ROOT/scripts/aws-win-spinup.sh" "$@"'';
                help = "Launch ephemeral Windows EC2 (us-west-2) with SSH+pubkey pre-configured and admin password baked in";
                category = "windows";
              }
              {
                name = "aws-win-rdp";
                command = ''exec "$PRJ_ROOT/scripts/aws-win-rdp.sh" "$@"'';
                help = "macOS: open the current aws-win-spinup instance in Windows App with admin password on clipboard";
                category = "windows";
              }
              {
                name = "aws-win-destroy";
                command = ''exec "$PRJ_ROOT/scripts/aws-win-destroy.sh" "$@"'';
                help = "Terminate all claudette-spinup tagged EC2 instances in AWS_REGION (default us-west-2) and scrub local state";
                category = "windows";
              }
              {
                name = "coverage";
                command = ''exec make -C "$PRJ_ROOT" coverage'';
                help = "Run tests with coverage (terminal summary + lcov + HTML report)";
                category = "quality";
              }
              # AUR packaging helpers. PKGBUILDs live under
              # packaging/aur/; the release-please workflow drives
              # the production push. These commands are for local
              # iteration before opening a PR.
              {
                name = "aur-update";
                command = ''exec "$PRJ_ROOT/scripts/aur/update-pkgbuild.sh" "$@"'';
                help = "Refresh pkgver + sha256sums in an AUR PKGBUILD against a release (`aur-update claudette-bin 0.24.0`)";
                category = "packaging";
              }
              {
                name = "aur-test";
                command = ''exec "$PRJ_ROOT/scripts/aur/test-in-docker.sh" "$@"'';
                help = "Boot Arch + XFCE + noVNC at http://localhost:6080/; optionally builds + installs a PKGBUILD (`aur-test claudette-bin`)";
                category = "packaging";
              }
            ];
          };

          # -- Formatting --------------------------------------------------------
          treefmt = {
            projectRootFile = "flake.nix";
            programs.nixfmt.enable = true;
            programs.rustfmt = {
              enable = true;
              package = rustToolchain;
            };
          };
        };
    };
}
