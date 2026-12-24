//! Tools for working on rsh, which are not shipped. The rules that Clippy does
//! not know are in `tests/rules.rs`.

#![expect(clippy::disallowed_methods, reason = "none of this is in the shell")]

mod bench;
mod commits;
mod hooks;
mod windows;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const USAGE: &str = "\
usage: rsh-dev hooks                    let git check commits
       rsh-dev commit-msg <file>        check the message of a commit
       rsh-dev pre-push <remote> [url]  check and test commits, read from git
       rsh-dev windows <cargo options>  run cargo for Windows, and tests in Wine
       rsh-dev bench <rsh-run>          compare speed and memory with bash and dash
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["hooks"] => hooks::install(),
        ["commit-msg", file] => hooks::commit_msg(file),
        ["pre-push", remote, ..] => hooks::pre_push(remote),
        ["windows", command, ref rest @ ..] => windows::cargo(command, rest),
        ["bench", program] => bench::run(program),
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{}", message.trim_end());
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn cache(name: &str) -> Result<PathBuf, String> {
    let set = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let usual = || Some(std::env::home_dir()?.join(".cache"));
    let dir = set.filter(|dir| dir.is_absolute()).or_else(usual);
    Ok(dir.ok_or("no home directory")?.join(name))
}

/// Runs a program that shows its own output.
fn run(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().display().to_string();
    let status = command.status().map_err(|e| format!("{name}: {e}"))?;
    let failed = || format!("`{name}` failed with {status}");
    status.success().then_some(()).ok_or_else(failed)
}

/// The output of a program, without the line break at the end.
fn read(command: &mut Command) -> Result<String, String> {
    let name = command.get_program().display().to_string();
    let output = command.stderr(Stdio::inherit()).output();
    let output = output.map_err(|e| format!("{name}: {e}"))?;
    if !output.status.success() {
        return Err(format!("`{name}` failed with {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}
