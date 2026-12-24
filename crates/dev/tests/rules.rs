//! The rules of AGENTS.md that neither the compiler nor Clippy knows.
//!
//! Each returns the places that break it. It is tried on the repository, and
//! on something that it must refuse.

#![expect(clippy::disallowed_methods, reason = "nobody waits for a test")]

use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// A larger file is about more than one thing.
const FILE_LINES: usize = 600;
const AGENTS_LINES: usize = 100;
/// How many lines in a row may not be somewhere else too.
const SAME_LINES: usize = 8;

/// Each one costs size and memory. Ask the user before adding any.
const DEPENDENCIES: [&str; 11] = [
    "rsh-core",
    "crossterm",
    "ctrlc",
    "flate2",
    "ignore",
    "nix",
    "nucleo-matcher",
    "portable-pty",
    "regex-lite",
    "unicode-width",
    "vt100",
];
/// Crates that have no dependencies but `rsh-core`.
const ALONE: [&str; 4] = ["core", "dev", "docs", "run"];

/// Files that may tell systems apart. Add one only if no other can do it.
const PLATFORM: [&str; 14] = [
    "crates/core/src/builtins.rs",
    "crates/core/src/commands.rs",
    "crates/core/src/files.rs",
    "crates/core/src/paths.rs",
    "crates/shell/src/complete.rs",
    "crates/shell/src/dirs.rs",
    "crates/shell/src/files.rs",
    "crates/shell/src/finder.rs",
    "crates/shell/src/foreground.rs",
    "crates/shell/src/main.rs",
    "crates/shell/src/state/mod.rs",
    "crates/shell/src/state/running.rs",
    "crates/shell/src/store.rs",
    "crates/shell/src/tasks.rs",
];

struct File {
    /// From the top of the repository, with `/`.
    path: String,
    text: String,
}

impl File {
    fn is_source(&self) -> bool {
        self.path.ends_with(".rs") && self.path.contains("/src/")
    }

    /// The lines that break a rule, as places to click on.
    fn find(&self, wrong: impl Fn(&str) -> bool) -> Vec<String> {
        let lines = self.text.lines().enumerate();
        let wrong = lines.filter(|(_, line)| wrong(line));
        wrong
            .map(|(at, line)| format!("{}:{}: {}", self.path, at + 1, line.trim()))
            .collect()
    }
}

type Rule = fn(&[File]) -> Vec<String>;

#[track_caller]
fn keep(rule: Rule, instead: &str, bad: &[(&str, &str)]) {
    for (path, text) in bad {
        let file = File {
            path: (*path).to_owned(),
            text: (*text).to_owned(),
        };
        assert_ne!(
            rule(&[file]),
            [""; 0],
            "this must be refused: {path}\n{text}"
        );
    }
    let mut files = Vec::new();
    collect(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        "",
        &mut files,
    );
    assert!(
        files
            .iter()
            .any(|file| file.path == "crates/dev/tests/rules.rs")
    );
    let found = rule(&files);
    assert!(found.is_empty(), "{}\n  = {instead}", found.join("\n"));
}

/// All text files, without what git and cargo keep.
fn collect(dir: &Path, name: &str, files: &mut Vec<File>) {
    let mut entries: Vec<_> = fs::read_dir(dir).expect("a directory").flatten().collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = format!("{name}{}", entry.file_name().to_string_lossy());
        let kind = entry.file_type().expect("a kind");
        if kind.is_dir() && !matches!(&*path, ".git" | "target" | "dist") {
            collect(&entry.path(), &format!("{path}/"), files);
        } else if let Ok(text) = fs::read_to_string(entry.path()) {
            files.push(File { path, text });
        }
    }
}

fn each(files: &[File], places: impl Fn(&File) -> Vec<String>) -> Vec<String> {
    files.iter().flat_map(places).collect()
}

/// Whether any of the words is in the line, and not only as a part of another.
fn has_word(line: &str, words: &[&str]) -> bool {
    let mut found = line.split(|c: char| !c.is_alphanumeric() && c != '_');
    found.any(|word| words.contains(&word))
}

#[test]
fn files_are_small() {
    fn rule(files: &[File]) -> Vec<String> {
        let long = files.iter().filter(|file| {
            let lines = file.text.lines().count();
            file.is_source() && lines > FILE_LINES
                || file.path == "AGENTS.md" && lines > AGENTS_LINES
        });
        long.map(|file| file.path.clone()).collect()
    }
    let instead = "too long: move a subject to its own file, or turn rules into checks";
    let bad = [
        ("crates/core/src/a.rs", &*"x\n".repeat(FILE_LINES + 1)),
        ("AGENTS.md", &*"x\n".repeat(AGENTS_LINES + 1)),
    ];
    keep(rule, instead, &bad);
}

#[test]
fn nothing_is_said_twice() {
    fn rule(files: &[File]) -> Vec<String> {
        let mut seen: HashMap<Vec<&str>, String> = HashMap::new();
        let mut found = Vec::new();
        for file in files.iter().filter(|file| file.is_source()) {
            let lines = file.text.lines().enumerate();
            let lines = lines.map(|(at, line)| (at + 1, line.trim()));
            // Many files start alike, and short lines say little.
            let lines: Vec<(usize, &str)> = lines
                .filter(|(_, line)| {
                    let same = ["//", "use ", "#["];
                    line.len() > 3 && !same.iter().any(|start| line.starts_with(start))
                })
                .collect();
            let mut skip = 0;
            for (at, run) in lines.windows(SAME_LINES).enumerate() {
                let place = format!("{}:{}", file.path, run[0].0);
                let text = run.iter().map(|(_, line)| *line).collect();
                if at < skip {
                    continue;
                }
                if let Some(first) = seen.get(&text) {
                    found.push(format!("{place} repeats {first}"));
                    skip = at + SAME_LINES;
                } else {
                    seen.insert(text, place);
                }
            }
        }
        found
    }
    let lines: String = (0..SAME_LINES).map(|n| format!("line {n}\n")).collect();
    let bad = [("crates/core/src/a.rs", &*lines.repeat(2))];
    keep(rule, "share the code", &bad);
}

#[test]
fn no_code_in_comments() {
    fn rule(files: &[File]) -> Vec<String> {
        let rust = |file: &File| file.path.ends_with(".rs");
        each(files, |file| {
            file.find(|line| {
                let comment = line.trim_start().strip_prefix("//").unwrap_or_default();
                let code = [";", "{", "}", "),"]
                    .iter()
                    .any(|end| comment.ends_with(end));
                rust(file) && code && !comment.starts_with(['/', '!'])
            })
        })
    }
    let bad = [
        ("a.rs", "    // let x = 1;"),
        ("a.rs", "// if x {"),
        ("a.rs", "//call(x),"),
    ];
    keep(rule, "delete it, as git remembers it", &bad);
}

#[test]
fn nothing_is_left_for_later() {
    fn rule(files: &[File]) -> Vec<String> {
        // In parts, or this file would break the rule.
        let words = [["TO", "DO"], ["FIX", "ME"], ["XX", "X"], ["HA", "CK"]].map(|w| w.concat());
        let words = words.each_ref().map(String::as_str);
        each(files, |file| {
            let code = file.path.ends_with(".rs") || file.path == "justfile";
            file.find(|line| code && has_word(line, &words))
        })
    }
    let bad = [("a.rs", &*["// TO", "DO: more"].concat())];
    keep(rule, "unfinished work belongs in ROADMAP.md", &bad);
}

#[test]
fn rustfmt_lays_out_all_code() {
    fn rule(files: &[File]) -> Vec<String> {
        let skip = ["rustfmt", "skip"].join("::");
        each(files, |file| file.find(|line| line.contains(&skip)))
    }
    let bad = [("a.rs", &*["#[rustfmt", "skip]"].join("::"))];
    keep(rule, "let rustfmt do it", &bad);
}

#[test]
fn platform_code_is_isolated() {
    fn rule(files: &[File]) -> Vec<String> {
        each(files, |file| {
            let known = !file.is_source() || PLATFORM.contains(&&*file.path);
            file.find(|line| {
                let asks = has_word(line, &["cfg", "cfg_attr"]);
                let systems = ["windows", "unix", "target_os", "target_family"];
                !known && asks && has_word(line, &systems)
            })
        })
    }
    let path = "crates/core/src/glob.rs";
    let bad = [
        (path, "#[cfg(windows)]"),
        (path, "if cfg!(unix) {"),
        (path, "#[cfg(not(target_os = \"macos\"))]"),
        (path, "#[cfg_attr(all(test, unix), expect(x))]"),
    ];
    keep(rule, "put it in one of the files in `PLATFORM`", &bad);
}

#[test]
fn dependencies_are_few() {
    fn rule(files: &[File]) -> Vec<String> {
        each(files, |file| {
            if !file.path.ends_with("Cargo.toml") {
                return Vec::new();
            }
            let alone = ALONE
                .iter()
                .any(|name| file.path == format!("crates/{name}/Cargo.toml"));
            let refused = |name: &str| !DEPENDENCIES.contains(&name) || alone && name != "rsh-core";
            let mut found = Vec::new();
            let mut listed = false;
            for line in file.text.lines().map(str::trim) {
                let header = line
                    .strip_prefix('[')
                    .and_then(|line| line.strip_suffix(']'));
                let name = if let Some(header) = header {
                    // `[dependencies]`, or `[dependencies.name]` for only one.
                    let (_, after) = header.rsplit_once("dependencies").unwrap_or(("", "-"));
                    listed = after.is_empty();
                    after.strip_prefix('.')
                } else {
                    let name = line.split(['=', '.']).next().map(str::trim);
                    name.filter(|name| listed && !name.is_empty() && !name.starts_with('#'))
                };
                found.extend(
                    name.filter(|name| refused(name))
                        .map(|name| format!("{}: {name}", file.path)),
                );
            }
            found
        })
    }
    let shell = "crates/shell/Cargo.toml";
    let bad = [
        (shell, "[dependencies]\nserde = \"1\""),
        (
            shell,
            "[target.'cfg(unix)'.dev-dependencies]\nserde.workspace = true",
        ),
        (shell, "[build-dependencies.serde]\nversion = \"1\""),
        ("Cargo.toml", "[workspace.dependencies]\nserde = \"1\""),
        ("crates/core/Cargo.toml", "[dependencies]\nnix = \"0.32\""),
    ];
    keep(
        rule,
        "do without it, or ask the user before listing it",
        &bad,
    );
}

#[test]
fn one_file_instructs_all_agents() {
    fn rule(files: &[File]) -> Vec<String> {
        let names = files.iter().filter(|file| {
            let name = file.path.rsplit('/').next().unwrap_or_default();
            name.starts_with("CLAUDE") && name.ends_with(".md")
                || matches!(
                    name,
                    "GEMINI.md" | ".cursorrules" | "copilot-instructions.md"
                )
        });
        names.map(|file| file.path.clone()).collect()
    }
    let bad = [
        ("CLAUDE.md", ""),
        ("crates/core/CLAUDE.local.md", ""),
        ("GEMINI.md", ""),
    ];
    keep(rule, "write it in AGENTS.md", &bad);
}

#[test]
fn no_shell_scripts() {
    fn rule(files: &[File]) -> Vec<String> {
        let scripts = files.iter().filter(|file| {
            let first = file.text.lines().next().unwrap_or_default();
            let shells = ["sh", "bash", "dash", "zsh", "fish"];
            let runs = first.starts_with("#!") && has_word(first, &shells);
            // The benchmarks compare one in rsh with the same for others.
            let twin = file
                .path
                .strip_suffix("sh")
                .map(|path| format!("{path}rsh"));
            let compared = file.path.starts_with("bench/")
                && files.iter().any(|other| Some(&other.path) == twin.as_ref());
            (runs || file.path.ends_with(".sh")) && !compared
        });
        scripts.map(|file| file.path.clone()).collect()
    }
    let bad = [
        ("scripts/check.sh", ""),
        ("bench/run.sh", ""),
        ("hooks/pre-push", "#!/usr/bin/env bash\n"),
    ];
    keep(rule, "write it in Rust, in `crates/dev`", &bad);
}
