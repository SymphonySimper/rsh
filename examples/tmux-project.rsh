#!/usr/bin/env rsh-run

use std::{env, fs, io};

/// Go to the session of a project, or start one
fn main() -> Result<()> {
    let root = env::home() / "Projects";
    let mut names = [];
    for dir in fs::glob("{root}/*/*")? {
        if dir.is_dir() {
            names.push(dir.relative_to(root)?.to_str());
        }
    }
    match io::choose("Project", names)? {
        Some(name) => open(name, root / name),
        None => Ok(()),
    }
}

fn open(name: str, dir: path) -> Result<()> {
    // Without the `=`, tmux also takes a name that only starts like this.
    if !cmd!("tmux has-session -t ={name}").status()?.success() {
        cmd!("tmux new-session -d -s {name} -c {dir}").status()?.exit_ok()?;
    }
    cmd!("tmux switch-client -t {name}:").status()?.exit_ok()
}
