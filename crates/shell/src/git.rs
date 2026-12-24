//! Names from a `git` repository, for completion.

#![expect(clippy::disallowed_methods, reason = "lookups run in threads")]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::complete::Item;
use crate::prompt::git_dir;

/// Whether the next argument of `git` can be a branch.
pub fn takes_branch(args: &[String]) -> bool {
    const COMMANDS: [&str; 10] = [
        "checkout",
        "switch",
        "merge",
        "rebase",
        "branch",
        "log",
        "diff",
        "show",
        "reset",
        "cherry-pick",
    ];
    args.first()
        .is_some_and(|first| COMMANDS.contains(&first.as_str()))
}

/// The branches and tags of this repository.
pub fn refs() -> Vec<Item> {
    let here = std::env::current_dir().unwrap_or_default();
    let Some(mut git) = git_dir(&here) else {
        return Vec::new();
    };
    // Worktrees share their branches.
    if let Ok(common) = fs::read_to_string(git.join("commondir")) {
        git = git.join(common.trim());
    }
    let kinds = [
        ("heads", "branch"),
        ("remotes", "remote branch"),
        ("tags", "tag"),
    ];
    let mut found = Vec::new();
    for (kind, help) in kinds {
        let mut names = BTreeSet::new();
        let root = git.join("refs").join(kind);
        collect_files(&root, "", &mut names);
        let packed = fs::read_to_string(git.join("packed-refs")).unwrap_or_default();
        let prefix = format!("refs/{kind}/");
        let packed = packed.lines().filter_map(|line| line.split_once(' '));
        names.extend(packed.filter_map(|(_, name)| Some(name.strip_prefix(&prefix)?.to_owned())));
        found.extend(names.iter().map(|name| Item::new(name, help)));
    }
    found
}

fn collect_files(dir: &Path, prefix: &str, names: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let name = format!("{prefix}{name}");
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_files(&entry.path(), &format!("{name}/"), names);
        } else {
            names.insert(name);
        }
    }
}
