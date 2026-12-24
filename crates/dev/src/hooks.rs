//! Git runs these before it accepts a commit, and before a push.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use crate::{cache, commits, read, root, run};

/// Has git run this program, as its settings say, so there are no scripts.
pub fn install() -> Result<(), String> {
    for event in ["commit-msg", "pre-push"] {
        let command = format!("cargo run --quiet --package rsh-dev -- {event}");
        for (key, value) in [("event", event), ("command", &command)] {
            let key = format!("hook.rsh-{event}.{key}");
            run(git().args(["config", "set", "--all", &key, value]))?;
        }
        // Older ones ignore these settings without a word.
        let listed = read(git().args(["hook", "list", event])).unwrap_or_default();
        if !listed.contains(&format!("rsh-{event}")) {
            return Err("git does not run the hooks in its settings: update git".to_owned());
        }
    }
    Ok(())
}

pub fn commit_msg(file: &str) -> Result<(), String> {
    let text = fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    // Git adds comments, and the changes below a line with scissors.
    let text = text.split("\n# ------------------------ >8").next();
    let lines = text.unwrap_or_default().lines();
    let lines: Vec<&str> = lines
        .filter(|line| !line.starts_with('#'))
        .map(str::trim_end)
        .collect();
    check("the message", lines.join("\n").trim())
}

fn check(name: &str, message: &str) -> Result<(), String> {
    let crates = fs::read_dir(root().join("crates")).map_err(|e| format!("crates: {e}"))?;
    let crates = crates.flatten().map(|dir| dir.file_name());
    let mut areas: Vec<String> = crates.filter_map(|name| name.into_string().ok()).collect();
    areas.sort();
    // The crate `docs` writes a part of the folder, so they share a name.
    areas.extend(["bench", "repo", "treewide"].map(str::to_owned));
    let mistakes = commits::mistakes(message, &areas, |hash| {
        read(git().args(["log", "-1", "--format=%s", hash])).ok()
    });
    if mistakes.is_empty() {
        return Ok(());
    }
    Err(format!("{name}: {}", mistakes.join(&format!("\n{name}: "))))
}

/// Checks out each commit and tests it by itself, so that changes which are
/// not committed cannot hide a mistake.
pub fn pre_push(remote: &str) -> Result<(), String> {
    let mut commits = Vec::new();
    for line in io::stdin().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let new = line.split(' ').nth(1).ok_or("git sent no commit")?;
        // Only zeros delete a branch.
        if new.bytes().any(|b| b != b'0') {
            let known = format!("--remotes={remote}");
            let list = read(git().args(["rev-list", "--reverse", new, "--not", &known]))?;
            commits.extend(list.lines().map(str::to_owned));
        }
    }
    let mut named = Vec::new();
    for commit in &commits {
        let name = read(git().args(["log", "-1", "--format=%h %s", commit]))?;
        check(
            &name,
            &read(git().args(["log", "-1", "--format=%B", commit]))?,
        )?;
        named.push((commit, name));
    }
    if named.is_empty() {
        return Ok(());
    }

    // Not in the repository, where Clippy would find the settings of now.
    let place = cache("rsh-push")?;
    let tree = place.join("tree");
    if !tree.join(".git").exists() {
        run(git().args(["worktree", "prune"]))?;
        run(git()
            .args(["worktree", "add", "--quiet", "--force", "--detach"])
            .arg(&tree))?;
    }
    for (commit, name) in named {
        eprintln!("testing {name}");
        run(git()
            .current_dir(&tree)
            .args(["checkout", "--quiet", "--force", "--detach", commit]))?;
        test(&tree, &place.join("build")).map_err(|output| {
            let lines: Vec<&str> = output.lines().collect();
            let end = lines[lines.len().saturating_sub(60)..].join("\n");
            format!("{end}\nnot pushed: the tests fail for {name}")
        })?;
    }
    Ok(())
}

fn test(tree: &Path, build: &Path) -> Result<(), String> {
    let mut just = outside("just");
    just.arg("test").current_dir(tree);
    just.env("CARGO_TARGET_DIR", build)
        .stdin(std::process::Stdio::null());
    let output = just.output().map_err(|e| format!("just: {e}"))?;
    let text = [output.stdout, output.stderr].concat();
    let failed = || String::from_utf8_lossy(&text).into_owned();
    output.status.success().then_some(()).ok_or_else(failed)
}

fn git() -> Command {
    let mut git = outside("git");
    git.current_dir(root());
    git
}

/// Git tells its hooks where the repository is, which would mislead commands
/// that work on another checkout.
fn outside(program: &str) -> Command {
    let mut command = Command::new(program);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
}
