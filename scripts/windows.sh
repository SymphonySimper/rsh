#!/usr/bin/env bash
# Runs cargo for Windows from Linux, with a toolchain kept in target/.
#   scripts/windows.sh build --release -p rsh-shell
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTUP_HOME="$PWD/target/rustup"
triple=x86_64-pc-windows-gnu
if ! compgen -G "$RUSTUP_HOME/toolchains/stable-*/bin/cargo" >/dev/null; then
    nix run nixpkgs#rustup -- toolchain install stable --profile minimal --target "$triple" --no-self-update
fi
bin=$(dirname "$RUSTUP_HOME"/toolchains/stable-*/bin/cargo)
gcc=$(nix build --no-link --print-out-paths 'nixpkgs#pkgsCross.mingwW64.stdenv.cc^out')
pthreads=$(nix build --no-link --print-out-paths 'nixpkgs#pkgsCross.mingwW64.windows.pthreads^out')
export PATH="$gcc/bin:$PATH" RUSTC="$bin/rustc"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export RUSTFLAGS="-L native=$pthreads/lib"
exec "$bin/cargo" "$@" --target-dir "${WINDOWS_TARGET:-target/windows}" --target "$triple"
