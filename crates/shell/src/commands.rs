//! The commands and keys of the shell, for `help`, completion and the
//! documentation.

/// Name, usage and description of commands that act on the shell itself.
pub const COMMANDS: [(&str, &str, &str); 11] = [
    (
        "cd",
        "[dir]",
        "Go to a directory; home without one, back with `-`",
    ),
    (
        "z",
        "[-l | -d] <dir or words>",
        "Go to a directory and remember it, or to one it remembers, by parts of its path: the shortest path wins. -l: list them, -d: choose one to forget",
    ),
    (
        "run",
        "[command] [arguments]",
        "Run a command of this project, from `run.rsh` here or in a directory above, or list them",
    ),
    (
        "time",
        "<command>",
        "Run a command, or a whole pipe, and show how long it took",
    ),
    (
        "tasks",
        "[[-k] number]",
        "Show lines running in the background, which end with `&`, or the output of one. -k: stop it",
    ),
    (
        "learn",
        "<program>",
        "Read a program's `--help` for completion",
    ),
    (
        "pick",
        "[words]",
        "Fuzzy finder: choose a line of a pipe, or a file. Ctrl+R opens it for earlier lines, Ctrl+T for files, Alt+C for directories",
    ),
    ("which", "<name>", "Show what a command runs"),
    (
        "history",
        "[-l]",
        "Show earlier lines. -l: every time one was run, with when and where",
    ),
    (
        "help",
        "[name]",
        "Show this, or what a built-in function does",
    ),
    ("exit", "[status]", "Leave the shell"),
];

/// Name, options and description of commands that work with files.
pub const FILES: [(&str, &str, &str); 12] = [
    ("ls", "alh1", "List files. -a: hidden too, -l: details"),
    ("cat", "", "Show files"),
    ("pwd", "", "Show the current directory"),
    ("mkdir", "p", "Create directories, with their parents"),
    ("touch", "", "Create files, or mark them as changed now"),
    (
        "rm",
        "rRf",
        "Delete files. -r: directories too, -f: ignore missing",
    ),
    ("cp", "rR", "Copy files. -r: directories too"),
    ("mv", "", "Move or rename files"),
    (
        "open",
        "",
        "Open files, directories and addresses, as a double click would",
    ),
    (
        "search",
        "iFl",
        "Find text by pattern. -i: any case, -F: exact text, -l: only names",
    ),
    (
        "replace",
        "iF",
        "Replace text by pattern, in files or from a pipe. -F: exact text",
    ),
    ("clear", "", "Clear the screen"),
];

/// What keys do while typing.
pub const KEYS: [(&str, &str); 9] = [
    ("Tab", "Complete, with descriptions"),
    ("Right, Ctrl+E", "Take the suggestion; Alt+F takes one word"),
    ("Up, Down", "Earlier lines that start the same way"),
    ("Ctrl+R", "Find an earlier line, by parts of it"),
    ("Ctrl+T", "Find a file, and add it to the line"),
    ("Alt+C", "Find a directory, and go there"),
    ("Alt+E", "Change the line in your editor"),
    ("Alt+Enter", "Start a new row in the same line"),
    ("Ctrl+C", "Drop the line, or stop what is running"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Commands that make no sense in a script. Any other is short for a
    /// function, which `signatures/mod.rs` in `core` names.
    const ONLY_HERE: [&str; 13] = [
        "z", "run", "time", "tasks", "learn", "pick", "which", "history", "help", "exit", "search",
        "replace", "clear",
    ];

    #[test]
    fn others_are_short_for_a_function() {
        let own = COMMANDS.iter().map(|(name, ..)| *name);
        for name in own.chain(FILES.iter().map(|(name, ..)| *name)) {
            let refused =
                rsh_core::check_loose(&format!("cmd!(\"{name}\").status()?.exit_ok()?;")).is_err();
            assert_ne!(refused, ONLY_HERE.contains(&name), "{name}");
        }
    }
}
