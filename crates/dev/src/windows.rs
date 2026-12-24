//! Runs cargo for Windows from Linux, with a toolchain kept in `target/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{cache, read, root, run};

const TARGET: &str = "x86_64-pc-windows-gnu";

pub fn cargo(command: &str, options: &[&str]) -> Result<(), String> {
    let root = root().canonicalize().map_err(|e| e.to_string())?;
    let home = root.join("target/rustup");
    let bin = match toolchain(&home) {
        Some(bin) => bin,
        None => {
            install(&home)?;
            toolchain(&home).ok_or("the toolchain has no Clippy")?
        }
    };
    let gcc = nix("pkgsCross.mingwW64.stdenv.cc^out")?;
    let threads = nix("pkgsCross.mingwW64.windows.pthreads^out")?;
    let usual = std::env::var_os("PATH").unwrap_or_default();
    let dirs = [bin.clone(), gcc.join("bin")].into_iter();
    let path = std::env::join_paths(dirs.chain(std::env::split_paths(&usual)));

    let mut cargo = Command::new(bin.join("cargo"));
    cargo
        // Before `--`, after which come the options of the tests or lints.
        .args([
            command,
            "--target-dir",
            "target/windows",
            "--target",
            TARGET,
        ])
        .args(options)
        .current_dir(&root)
        .env("PATH", path.map_err(|e| e.to_string())?)
        .env("RUSTUP_HOME", &home)
        .env("RUSTC", bin.join("rustc"))
        .env(
            "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER",
            "x86_64-w64-mingw32-gcc",
        )
        .env("RUSTFLAGS", format!("-L native={}/lib", threads.display()));
    if command != "test" {
        return run(&mut cargo);
    }

    // Wine without a display, so that it opens no windows on the desktop, and
    // without the installers that it would show.
    let wine = nix("wineWow64Packages.stable")?.join("bin");
    let prefix = cache("rsh-wine")?;
    cargo
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("WINEPREFIX", &prefix)
        .env("WINEDEBUG", "-all")
        .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
        .env(
            "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER",
            wine.join("wine"),
        );
    let result = run(&mut cargo);
    // It stays otherwise. There is none if nothing was run.
    let _ = Command::new(wine.join("wineserver"))
        .arg("-k")
        .env("WINEPREFIX", &prefix)
        .status();
    result
}

/// Where the programs of the toolchain are, if it is there with Clippy.
fn toolchain(home: &Path) -> Option<PathBuf> {
    let all = fs::read_dir(home.join("toolchains")).ok()?.flatten();
    let mut bins = all.map(|toolchain| toolchain.path().join("bin"));
    bins.find(|bin| bin.join("cargo-clippy").exists())
}

fn install(home: &Path) -> Result<(), String> {
    let mut rustup = Command::new("nix");
    rustup
        .args(["run", "nixpkgs#rustup", "--"])
        .args(["toolchain", "install", "stable", "--no-self-update"])
        .args(["--profile", "minimal", "--component", "clippy"])
        .args(["--target", TARGET])
        .env("RUSTUP_HOME", home);
    run(&mut rustup)
}

/// Where Nix keeps a package.
fn nix(package: &str) -> Result<PathBuf, String> {
    let package = format!("nixpkgs#{package}");
    let mut build = Command::new("nix");
    let path = read(build.args(["build", "--no-link", "--print-out-paths", &package]))?;
    Ok(path.into())
}
