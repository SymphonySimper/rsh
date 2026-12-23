//! Learns a program's options from its manual page.
//!
//! Pages are written in one of two formats. In `man`, options are paragraphs
//! with a heading that starts with `-`. In `mdoc`, they are list items made of
//! `Fl` (flag) and `Ar` (argument) parts. What is found is kept in a small file
//! per program, so that each page is read once, and Windows can use files made
//! elsewhere.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::MultiGzDecoder;

#[derive(Clone, Debug, PartialEq)]
pub struct Flag {
    pub name: String,
    pub help: String,
}

const SECTIONS: [&str; 3] = ["man1", "man8", "man6"];
/// No page is this long; stop reading if one claims to be.
const MAX_PAGE: u64 = 16 << 20;
/// Changes when the parser does, so that old files are not used.
const VERSION: &str = "1";

/// Marks a file made from `--help`, which is newer than any page.
const LEARNED: &str = "learned";

/// The options of a program, or of one of its commands such as `git-commit`.
pub fn flags(page: &str, cache: &Path) -> Vec<Flag> {
    if page.contains(['/', '\\', '\0']) || page.starts_with('.') {
        return Vec::new();
    }
    let file = cache.join(format!("{page}.txt"));
    let kept = fs::read_to_string(&file).ok();
    let found = find_page(page);
    // The first line names the page as it was then.
    let stamp = found.as_deref().map(stamp).unwrap_or_default();
    if let Some(kept) = &kept {
        let (first, rest) = kept.split_once('\n').unwrap_or((kept, ""));
        if found.is_none() || first == stamp || first == LEARNED {
            return rest.lines().filter_map(parse_kept).collect();
        }
    }
    let Some(text) = found.and_then(|path| read_page(&path, MAX_PAGE)) else {
        return Vec::new();
    };
    let flags = parse(&text);
    let mut kept = stamp + "\n";
    for flag in &flags {
        kept += &format!("{}\t{}\n", flag.name, flag.help);
    }
    // Only slower without it.
    let _ = fs::create_dir_all(cache).and_then(|()| fs::write(file, kept));
    flags
}

fn parse_kept(line: &str) -> Option<Flag> {
    let (name, help) = line.split_once('\t')?;
    Some(Flag {
        name: name.to_owned(),
        help: help.to_owned(),
    })
}

fn stamp(path: &Path) -> String {
    let info = path.metadata().ok();
    let time = info.as_ref().and_then(|m| m.modified().ok());
    let time = time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    let size = info.map_or(0, |m| m.len());
    format!(
        "{VERSION} {} {size} {}",
        time.map_or(0, |t| t.as_secs()),
        path.display()
    )
}

/// The commands of a program that have pages, as `git-commit` does for `git`.
pub fn commands(program: &str, cache: &Path) -> Vec<Flag> {
    let prefix = format!("{program}-");
    let learned = fs::read_to_string(cache.join(format!("{program}.commands.txt")));
    let learned = learned.unwrap_or_default();
    let mut found: Vec<Flag> = learned.lines().filter_map(parse_kept).collect();
    for dir in man_dirs() {
        let Ok(entries) = fs::read_dir(dir.join("man1")) else {
            continue;
        };
        for entry in entries.flatten() {
            let file = entry.file_name();
            let Some(name) = file.to_str().and_then(|f| f.strip_prefix(&prefix)) else {
                continue;
            };
            let Some((name, _)) = name.split_once(".1") else {
                continue;
            };
            if name.is_empty() || found.iter().any(|f| f.name == name) {
                continue;
            }
            // The one-line summary is near the start.
            let text = read_page(&entry.path(), 8192).unwrap_or_default();
            // `gh-pr-create` is `gh pr create`, but `git-cherry-pick` is
            // `git cherry-pick`.
            let nested = format!("{program} {}", name.replace('-', " "));
            if name.contains('-') && plain(&text).contains(&nested) {
                continue;
            }
            // `ssh-add` is a program of its own.
            if rsh_core::find_program(&format!("{prefix}{name}"), None).is_some() {
                continue;
            }
            found.push(Flag {
                name: name.to_owned(),
                help: summary(&text),
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

fn man_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !dirs.contains(&dir) && dir.is_dir() {
            dirs.push(dir);
        }
    };
    if let Some(path) = std::env::var_os("MANPATH") {
        std::env::split_paths(&path).for_each(&mut add);
    }
    // Packages keep their pages next to their programs.
    if let Some(path) = std::env::var_os("PATH") {
        for bin in std::env::split_paths(&path) {
            if let Some(root) = bin.parent() {
                add(root.join("share/man"));
            }
        }
    }
    add("/usr/share/man".into());
    add("/usr/local/share/man".into());
    dirs
}

fn find_page(page: &str) -> Option<PathBuf> {
    man_dirs().into_iter().find_map(|dir| {
        SECTIONS.iter().find_map(|section| {
            let file = dir.join(section).join(format!("{page}.{}", &section[3..]));
            let gz = PathBuf::from(format!("{}.gz", file.display()));
            [gz, file].into_iter().find(|path| path.is_file())
        })
    })
}

fn read_page(path: &Path, limit: u64) -> Option<String> {
    let mut text = read_file(path, limit)?;
    // `.so man1/other.1` stands for another page.
    if let Some(other) = text.strip_prefix(".so ") {
        let other = path.parent()?.parent()?.join(other.lines().next()?.trim());
        let gz = PathBuf::from(format!("{}.gz", other.display()));
        text = read_file(&other, limit).or_else(|| read_file(&gz, limit))?;
    }
    Some(text)
}

fn read_file(path: &Path, limit: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    let read = if path.extension().is_some_and(|e| e == "gz") {
        MultiGzDecoder::new(file)
            .take(limit)
            .read_to_end(&mut bytes)
    } else {
        file.take(limit).read_to_end(&mut bytes)
    };
    read.ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The text after the `-` in "git-commit - Record changes".
fn summary(text: &str) -> String {
    let mut lines = text.lines().skip_while(|line| {
        let line = line.to_uppercase();
        !(line.starts_with(".SH") && line.contains("NAME"))
    });
    let line = lines.find(|line| !line.starts_with(".SH") && !line.starts_with("'\\\""));
    let line = plain(line.unwrap_or_default());
    line.split_once(" - ")
        .map_or(String::new(), |(_, help)| shorten(help))
}

/// Finds the options described in a page.
pub fn parse(text: &str) -> Vec<Flag> {
    let mut flags: Vec<Flag> = Vec::new();
    // Option names whose description has not started yet.
    let mut names: Vec<String> = Vec::new();
    let mut help = String::new();
    // Whether the next text line is a heading.
    let mut heading = false;

    let mut finish = |names: &mut Vec<String>, help: &mut String| {
        let short = shorten(help);
        for name in names.drain(..) {
            if !flags.iter().any(|flag| flag.name == name) {
                let help = short.clone();
                flags.push(Flag { name, help });
            }
        }
        help.clear();
    };

    for line in text.lines() {
        let line = line.trim_end();
        let Some(request) = line.strip_prefix(['.', '\'']) else {
            let line = plain(line);
            if heading && !line.trim().is_empty() {
                heading = false;
                let found = option_names(&line);
                if !found.is_empty() {
                    if !help.is_empty() {
                        finish(&mut names, &mut help);
                    }
                    names.extend(found);
                    continue;
                }
                if names.is_empty() {
                    continue;
                }
            }
            if !names.is_empty() {
                help.push(' ');
                help.push_str(&line);
            }
            continue;
        };
        let request = request.trim_start();
        let (name, rest) = request.split_once([' ', '\t']).unwrap_or((request, ""));
        match name {
            "TP" | "TQ" | "PP" | "P" | "LP" | "HP" => {
                if !help.trim().is_empty() {
                    finish(&mut names, &mut help);
                }
                heading = true;
            }
            "IP" => {
                let first = arguments(rest).into_iter().next().unwrap_or_default();
                let found = option_names(&plain(&first));
                if found.is_empty() && names.is_empty() {
                    continue;
                }
                if !help.trim().is_empty() || found.is_empty() {
                    finish(&mut names, &mut help);
                }
                names.extend(found);
                heading = false;
            }
            "It" => {
                if !help.trim().is_empty() {
                    finish(&mut names, &mut help);
                }
                names.extend(mdoc_names(rest));
                heading = false;
            }
            "SH" | "SS" | "Sh" | "Ss" | "El" => {
                finish(&mut names, &mut help);
                heading = false;
            }
            // Text in another font.
            "B" | "I" | "BR" | "RB" | "BI" | "IB" | "IR" | "RI" | "SM" | "SB" => {
                let parts: Vec<String> = arguments(rest).iter().map(|a| plain(a)).collect();
                // `BR` and the like join their parts; `B` keeps the spaces.
                let line = parts.join(if name.len() == 2 && name != "SM" {
                    ""
                } else {
                    " "
                });
                let found = if heading {
                    option_names(&line)
                } else {
                    Vec::new()
                };
                if !found.is_empty() {
                    if !help.trim().is_empty() {
                        finish(&mut names, &mut help);
                    }
                    names.extend(found);
                    heading = false;
                } else if !names.is_empty() {
                    heading = false;
                    help.push(' ');
                    help.push_str(&line);
                }
            }
            "Pp" | "Bl" | "Bd" | "Ed" | "RS" | "RE" => {}
            // The words of an mdoc line, such as `.Ar file`.
            _ if name.len() == 2
                && name.starts_with(|c: char| c.is_ascii_uppercase())
                && !names.is_empty() =>
            {
                for word in rest.split_whitespace() {
                    let markup = word.len() == 2
                        && word.starts_with(|c: char| c.is_ascii_uppercase())
                        && word.ends_with(|c: char| c.is_ascii_lowercase());
                    if !markup {
                        let punctuation = matches!(word, "." | "," | ";" | ":" | ")");
                        if !punctuation {
                            help.push(' ');
                        }
                        help.push_str(&plain(word));
                    }
                }
            }
            _ => {}
        }
    }
    finish(&mut names, &mut help);
    flags
}

/// Keeps what `--help` printed for a program, as `page` names it. Returns how
/// many options and commands it described.
pub fn learn(page: &str, help: &str, cache: &Path) -> std::io::Result<(usize, usize)> {
    let (flags, commands) = parse_help(help);
    let lines = |list: &[Flag]| -> String {
        let lines = list.iter().map(|f| format!("{}\t{}\n", f.name, f.help));
        lines.collect()
    };
    fs::create_dir_all(cache)?;
    let file = cache.join(format!("{page}.txt"));
    if !flags.is_empty() {
        fs::write(file, format!("{LEARNED}\n{}", lines(&flags)))?;
    }
    if !commands.is_empty() {
        let file = cache.join(format!("{page}.commands.txt"));
        fs::write(file, lines(&commands))?;
    }
    Ok((flags.len(), commands.len()))
}

/// Finds options and commands in the output of `--help`.
fn parse_help(text: &str) -> (Vec<Flag>, Vec<Flag>) {
    let (mut flags, mut commands): (Vec<Flag>, Vec<Flag>) = (Vec::new(), Vec::new());
    let mut in_commands = false;
    // Descriptions may start on the line after.
    let mut waiting = 0;
    for line in text.lines() {
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();
        if trimmed.is_empty() {
            waiting = 0;
            continue;
        }
        if indent == 0 {
            in_commands = trimmed.to_lowercase().contains("commands");
            waiting = 0;
            continue;
        }
        // Two spaces separate a name from its description.
        let (name, help) = trimmed.split_once("  ").unwrap_or((trimmed, ""));
        let names = option_names(name);
        if !names.is_empty() {
            waiting = if help.is_empty() { names.len() } else { 0 };
            for name in names {
                if !flags.iter().any(|flag| flag.name == name) {
                    let help = shorten(help);
                    flags.push(Flag { name, help });
                }
            }
        } else if waiting > 0 {
            for flag in flags.iter_mut().rev().take(waiting) {
                flag.help = shorten(trimmed);
            }
            waiting = 0;
        } else if in_commands && indent <= 8 && !help.is_empty() {
            let name = name.split([',', ' ', ':']).next().unwrap_or_default();
            let valid = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
            if !name.is_empty() && name.chars().all(valid) {
                commands.push(Flag {
                    name: name.to_owned(),
                    help: shorten(help),
                });
            }
        }
    }
    (flags, commands)
}

/// Splits a request's arguments, in which quotes keep spaces.
fn arguments(rest: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in rest.trim().chars() {
        match c {
            _ if escaped => {
                word.push(c);
                escaped = false;
            }
            '\\' => {
                word.push(c);
                escaped = true;
            }
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Removes font changes and other escapes.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('f') | Some('F') => match chars.next() {
                Some('(') => {
                    chars.nth(1);
                }
                Some('[') => {
                    chars.by_ref().find(|c| *c == ']');
                }
                _ => {}
            },
            Some('(') => match (chars.next(), chars.next()) {
                (Some('a'), Some('q')) | (Some('c'), Some('q')) => out.push('\''),
                (Some('l' | 'r'), Some('q')) => out.push('"'),
                (Some('e' | 'h'), Some('m' | 'n' | 'y')) => out.push('-'),
                (Some('b'), Some('u')) => out.push('*'),
                _ => {}
            },
            Some('*') => match chars.next() {
                Some('(') => {
                    chars.nth(1);
                }
                Some('[') => {
                    chars.by_ref().find(|c| *c == ']');
                }
                _ => {}
            },
            // Something for the output device, such as a link: `\X'...'`.
            Some('X') => {
                let end = chars.next();
                chars.by_ref().find(|c| Some(*c) == end);
            }
            Some('s') => {
                // A size change: `\s-1`, `\s0`, `\s+2`.
                let mut rest = chars.clone();
                if matches!(rest.next(), Some('-' | '+')) {
                    chars.next();
                }
                chars.next();
            }
            Some('[') => {
                let name: String = chars.by_ref().take_while(|c| *c != ']').collect();
                match name.as_str() {
                    "aq" | "cq" => out.push('\''),
                    "lq" | "rq" => out.push('"'),
                    "en" | "em" | "hy" => out.push('-'),
                    _ => {}
                }
            }
            Some('-') => out.push('-'),
            Some('e') => out.push('\\'),
            Some(' ' | '~' | '0') => out.push(' '),
            Some('"') => break,
            Some('&' | '|' | '^' | '%' | ':' | '/' | ',' | 'c') | None => {}
            Some(c) => out.push(c),
        }
    }
    out
}

/// The options in a heading such as `-o, --output=FILE`.
fn option_names(line: &str) -> Vec<String> {
    let line = line.trim();
    if !line.starts_with('-') {
        return Vec::new();
    }
    let mut names = Vec::new();
    for part in line.split([',', '|', ' ', '\t']) {
        // `--color[=WHEN]` and `--[no-]edit`.
        let both = part.strip_prefix("--[no-]");
        let part = both.map_or(part.to_owned(), |rest| format!("--{rest}"));
        let end = part.find(['=', '[', '<', ':', '(', ')', ';', '"', '\'']);
        let name = part[..end.unwrap_or(part.len())].trim_end_matches('.');
        if !is_option(name) {
            continue;
        }
        if both.is_some() {
            names.push(format!("--no-{}", &name[2..]));
        }
        names.push(name.to_owned());
    }
    names
}

fn is_option(name: &str) -> bool {
    let body = name.trim_start_matches('-');
    let dashes = name.len() - body.len();
    (1..=2).contains(&dashes)
        && body.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '?')
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_?+.".contains(c))
        && name.len() < 40
}

/// The options in an mdoc item such as `Fl o , Fl -output Ar file`.
fn mdoc_names(rest: &str) -> Vec<String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let pairs = words.windows(2).filter(|pair| pair[0] == "Fl");
    let names = pairs.map(|pair| format!("-{}", plain(pair[1]).trim_matches(',')));
    names.filter(|name| is_option(name)).collect()
}

/// The first sentence, cut to fit on one line.
fn shorten(help: &str) -> String {
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = help
        .match_indices(". ")
        .map(|(at, _)| at)
        .find(|at| !help[..*at].ends_with("e.g") && !help[..*at].ends_with("i.e"));
    let help = help[..end.unwrap_or(help.len())].trim_end_matches('.');
    if help.chars().count() <= 80 {
        return help.to_owned();
    }
    let cut: String = help.chars().take(79).collect();
    let cut = cut
        .rsplit_once(' ')
        .map_or(cut.as_str(), |(start, _)| start);
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(page: &str, expected: &[(&str, &str)]) {
        let flags = parse(page);
        let found: Vec<_> = flags
            .iter()
            .map(|f| (f.name.as_str(), f.help.as_str()))
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn reads_man_pages() {
        check(
            ".SH OPTIONS\n.TP\n\\fB\\-a\\fR, \\fB\\-\\-all\\fR\ndo not ignore entries. More.\n\
             .TP\n.BR \\-o \", \" \\-\\-output =\\fIFILE\\fR\nWrite to\n.I FILE\n.SH X\ntext",
            &[
                ("-a", "do not ignore entries"),
                ("--all", "do not ignore entries"),
                ("-o", "Write to FILE"),
                ("--output", "Write to FILE"),
            ],
        );
    }

    #[test]
    fn reads_paragraph_headings() {
        check(
            ".PP\n\\-p, \\-\\-patch\n.RS 4\nUse the interactive interface\\&.\n.RE\n\
             .PP\n\\-\\-[no\\-]edit\n.RS 4\nLet the user edit\\&.\n.RE\n.PP\nOther text.",
            &[
                ("-p", "Use the interactive interface"),
                ("--patch", "Use the interactive interface"),
                ("--no-edit", "Let the user edit"),
                ("--edit", "Let the user edit"),
            ],
        );
    }

    #[test]
    fn reads_mdoc_pages() {
        check(
            ".Bl -tag\n.It Fl 4\nForces\n.Nm\nto use IPv4.\n.It Fl i Ar file\nReads\n.Ar file .\n.El",
            &[("-4", "Forces to use IPv4"), ("-i", "Reads file")],
        );
    }

    #[test]
    fn reads_help_output() {
        let help = "Usage: x\n\nCommands:\n    build, b    Compile it\n\nOptions:\n  -q, --quiet  Say less\n      --jobs <N>\n          How many. More\n";
        let (flags, commands) = parse_help(help);
        let show = |list: &[Flag]| -> Vec<String> {
            let lines = list.iter().map(|f| format!("{}: {}", f.name, f.help));
            lines.collect()
        };
        assert_eq!(
            show(&flags),
            ["-q: Say less", "--quiet: Say less", "--jobs: How many"]
        );
        assert_eq!(show(&commands), ["build: Compile it"]);
    }

    #[test]
    fn reads_summaries() {
        let page = ".SH \"NAME\"\ngit-add \\- Add file contents to the index\n.SH X";
        assert_eq!(summary(page), "Add file contents to the index");
    }
}
