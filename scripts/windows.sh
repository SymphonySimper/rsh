#!/usr/bin/env bash
# Runs cargo for Windows from Linux, with a toolchain kept in target/.
#   scripts/windows.sh build --release -p rsh-shell
#   scripts/windows.sh test -p rsh-shell --bin rsh
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTUP_HOME="$PWD/target/rustup"
triple=x86_64-pc-windows-gnu
if ! compgen -G "$RUSTUP_HOME/toolchains/stable-*/bin/cargo-clippy" >/dev/null; then
    nix run nixpkgs#rustup -- toolchain install stable --profile minimal --component clippy --target "$triple" --no-self-update
fi
bin=$(dirname "$RUSTUP_HOME"/toolchains/stable-*/bin/cargo)
gcc=$(nix build --no-link --print-out-paths 'nixpkgs#pkgsCross.mingwW64.stdenv.cc^out')
pthreads=$(nix build --no-link --print-out-paths 'nixpkgs#pkgsCross.mingwW64.windows.pthreads^out')
export PATH="$bin:$gcc/bin:$PATH" RUSTC="$bin/rustc"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export RUSTFLAGS="-L native=$pthreads/lib"
if [ "$1" = test ]; then
    # Wine without a display, so that it opens no windows on the desktop, and
    # without the installers that it would show.
    wine=$(nix build --no-link --print-out-paths 'nixpkgs#wineWow64Packages.stable')
    unset DISPLAY WAYLAND_DISPLAY
    export WINEPREFIX="${XDG_CACHE_HOME:-$HOME/.cache}/rsh-wine" WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml="
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER="$wine/bin/wine"
    trap '"$wine/bin/wineserver" -k || true' EXIT
fi
command=$1
shift
# Before `--`, after which come the options of the tests or lints.
"$bin/cargo" "$command" --target-dir "${WINDOWS_TARGET:-target/windows}" --target "$triple" "$@"
