# Several systems

Most scripts run on Linux, macOS and Windows as they are. Where a system needs something else, write a function for each and say which it is for, as in Rust:

```rsh
#[cfg(target_os = "linux")]
fn copy_text(text: str) -> Result<()> {
    cmd!("wl-copy").input(text).status()?.exit_ok()
}

#[cfg(target_os = "macos")]
fn copy_text(text: str) -> Result<()> {
    cmd!("pbcopy").input(text).status()?.exit_ok()
}

#[cfg(target_os = "windows")]
fn copy_text(text: str) -> Result<()> {
    cmd!("clip").input(text).status()?.exit_ok()
}

fn main() -> Result<()> {
    copy_text("hello")
}
```

The systems are `linux`, `macos` and `windows`. `not(...)` and `any(...)` combine them:

```rsh
#[cfg(not(target_os = "windows"))]
fn make_executable(file: path) -> Result<()> {
    cmd!("chmod +x {file}").status()?.exit_ok()
}

#[cfg(target_os = "windows")]
fn make_executable(_file: path) -> Result<()> {
    Ok(())
}

/// Install the package
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn install() -> Result<()> {
    make_executable(path("bin/tool"))
}
```

A [command](arguments.md) for other systems is not in the list, and Tab does not offer it.

## Checked everywhere

Unlike in Rust, functions for other systems are checked too. A mistake in the one for Windows shows on Linux, before anybody on Windows runs it. So does a call of something that a system lacks:

```rsh,refused
#[cfg(target_os = "macos")]
fn notify(text: str) -> Result<()> {
    cmd!("terminal-notifier -message {text}").status()?.exit_ok()
}

fn main() -> Result<()> {
    notify("done")
}
```

`rsh-run --check` says:

```text
error: `notify` does not exist on `linux` and `windows`
  = help: write a `notify` for it too, or only call it in a function for `macos`
```

All functions of one name have the same parameters and the same result. Only the programs for the system that runs the script must be installed.

## About this computer

```rsh
use std::{env, os};

print("{os::user()} on {os::hostname()}, with {os::name()}");
if let Some(distro) = os::distro() {
    print("{distro} {os::version().unwrap_or("without a version")}");
}
let settings = env::config_dir() / "my-tool.toml";
```

These read files of the system and start no program, so they take no time. `env::home()`, `env::temp_dir()` and `env::rsh_version()` are there too.

To do something else on another system, prefer `#[cfg(...)]` over comparing `os::name()`: only that is checked for all of them.
