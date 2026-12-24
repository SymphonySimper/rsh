//! Writes the reference pages of the documentation, from the comments in
//! `core/src/reference.rs` and the command tables of the shell.

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use rsh_core::reference::GROUPS;

#[path = "../../shell/src/commands.rs"]
mod commands;

fn main() -> ExitCode {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: rsh-docs <directory>");
        return ExitCode::from(2);
    };
    let dir = Path::new(&dir);
    let pages = [
        ("functions.md", functions()),
        ("methods.md", methods()),
        ("commands.md", shell()),
    ];
    let written = fs::create_dir_all(dir).and_then(|()| {
        pages
            .iter()
            .try_for_each(|(name, text)| fs::write(dir.join(name), text))
    });
    if let Err(e) = written {
        eprintln!("error: cannot write to {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn functions() -> String {
    let mut out = "# Functions\n\nThese are available everywhere. A `str` parameter also takes a `path`. At the prompt, `help spawn` shows the same text.\n".to_owned();
    for group in GROUPS.iter().filter(|group| group.owner.is_empty()) {
        write_group(&mut out, group);
    }
    out
}

fn methods() -> String {
    let mut out = "# Methods\n\nCalled on a value, as in `name.trim()`. `T` stands for any type. At the prompt, `help str.trim` shows the same text.\n".to_owned();
    for group in GROUPS.iter().filter(|group| !group.owner.is_empty()) {
        write_group(&mut out, group);
    }
    out
}

fn write_group(out: &mut String, group: &rsh_core::reference::Group) {
    let _ = write!(out, "\n## {}\n", group.title);
    for item in group.items {
        // The same name is in several groups, so give each its own address.
        let id = [group.owner, item.name].join("-").to_lowercase();
        let _ = write!(
            out,
            "\n### `{}` {{#{}}}\n\n```rsh\n{}\n```\n\n{}\n",
            item.name,
            id.trim_start_matches('-'),
            item.signature(group.owner),
            item.text()
        );
    }
}

fn shell() -> String {
    let safe = |text: &str| text.replace('|', "\\|");
    let mut out = "# Commands and keys\n\nThe commands below are part of `rsh`, so no program has to start for them. If you use an option that one of them does not know, the program of the same name runs instead.\n".to_owned();
    out += "\n## The shell itself\n\n| Command | What it does |\n| --- | --- |\n";
    for (name, usage, about) in commands::COMMANDS {
        let usage = format!("{name} {usage}");
        let _ = writeln!(out, "| `{}` | {} |", safe(usage.trim()), safe(about));
    }
    out += "\n## Files and text\n\n| Command | Options | What it does |\n| --- | --- | --- |\n";
    for (name, flags, about) in commands::FILES {
        let flags: Vec<String> = flags.chars().map(|flag| format!("`-{flag}`")).collect();
        let _ = writeln!(out, "| `{name}` | {} | {} |", flags.join(" "), safe(about));
    }
    out += "\n## Keys\n\n| Key | What it does |\n| --- | --- |\n";
    for (key, about) in commands::KEYS {
        let _ = writeln!(out, "| {key} | {} |", safe(about));
    }
    out
}
