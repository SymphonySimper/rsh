target := "x86_64-unknown-linux-gnu"
bin := "target" / target / "release/rsh-run"

default:
    @just --list

# Build the script runner and the shell; static, because loading shared libraries costs time and memory
build:
    RUSTFLAGS="-C target-feature=+crt-static -L native=$(nix build --no-link --print-out-paths nixpkgs#glibc.static)/lib" \
        cargo build --release -p rsh-run -p rsh-shell --target {{ target }}

# Run every test and check; git also does so before a push
test: hooks
    scripts/check-repo.sh
    cargo fmt --check
    cargo clippy --workspace --all-targets --quiet -- -D warnings
    cargo test --workspace --quiet

# Check the code for Windows, and run the tests that work in Wine
test-windows:
    scripts/windows.sh clippy --workspace --all-targets --quiet -- -D warnings
    scripts/windows.sh test --quiet -p rsh-core -p rsh-shell --lib --bins

# Let git check commits
[private]
hooks:
    git config core.hooksPath scripts/hooks

# Compare speed and memory with bash and dash
bench: build
    nix shell nixpkgs#dash nixpkgs#hyperfine nixpkgs#time -c bench/run.sh {{ bin }}

# Build the Windows programs into dist/
windows:
    scripts/windows.sh build --release -p rsh-run -p rsh-shell
    mkdir -p dist
    cp target/windows/x86_64-pc-windows-gnu/release/{rsh,rsh-run}.exe dist/

# Build the documentation into target/book/
docs: reference
    nix run nixpkgs#mdbook -- build docs

# Show the documentation in the browser, and reload it when a page changes
docs-open: reference
    nix run nixpkgs#mdbook -- serve docs --open

# Write the reference pages from the comments in the code
[private]
reference:
    cargo run --quiet -p rsh-docs -- docs/src
