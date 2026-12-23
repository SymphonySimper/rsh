//! Everyday commands that run inside the shell. Starting a program takes about
//! 200 ms on some Windows machines, and Windows does not have most of these.
//!
//! Each knows a few common options. With any other option, the shell runs the
//! program of the same name instead, if there is one.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use rsh_core::{Failed, reason};
use unicode_width::UnicodeWidthStr;

use crate::search;

/// Name, options and description of each command.
pub const COMMANDS: [(&str, &str, &str); 12] = [
    ("ls", "alh1", "List files. -a: hidden too, -l: details"),
    ("cat", "", "Show files"),
    ("echo", "n", "Show text. -n: without a new line"),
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

/// Where a command reads and writes.
pub struct Io<'a> {
    pub input: Option<Box<dyn Read + Send>>,
    pub out: Box<dyn Write + Send>,
    /// Whether output goes to the screen, and not to a file or program.
    pub terminal: bool,
    pub interrupt: &'a AtomicBool,
}

/// Options and other arguments.
pub struct Args<'a> {
    flags: Vec<char>,
    pub rest: Vec<&'a str>,
}

impl Args<'_> {
    pub fn has(&self, flag: char) -> bool {
        self.flags.contains(&flag)
    }
}

/// Splits off the options. Fails with the first one that is not known.
pub fn parse<'a>(name: &str, args: &'a [String]) -> Option<Result<Args<'a>, String>> {
    let (_, known, _) = COMMANDS.iter().find(|(n, ..)| *n == name)?;
    let mut flags = Vec::new();
    let mut rest = Vec::new();
    let mut only_rest = false;
    for arg in args {
        match arg.strip_prefix('-') {
            Some("-") if !only_rest => only_rest = true,
            Some(letters) if !letters.is_empty() && !only_rest => {
                if letters.chars().all(|c| known.contains(c)) {
                    flags.extend(letters.chars());
                } else if name == "echo" {
                    rest.push(arg.as_str());
                } else {
                    return Some(Err(format!("`{name}` does not know the option `{arg}`")));
                }
            }
            _ => rest.push(arg),
        }
        // After its first word, `echo` shows everything as it is.
        only_rest |= name == "echo" && !rest.is_empty();
    }
    Some(Ok(Args { flags, rest }))
}

/// Whether a command could wait for input forever, as from the keyboard or a
/// device. Only a program of its own can be stopped then.
pub fn may_block(name: &str, args: &[String], has_input: bool) -> bool {
    let special = |path: &String| fs::metadata(path).is_ok_and(|m| !m.is_file() && !m.is_dir());
    name == "cat" && (args.is_empty() && !has_input || args.iter().any(special))
}

pub fn run(name: &str, args: &Args, io: &mut Io) -> Result<(), Failed> {
    let result = match name {
        "ls" => ls(args, io),
        "cat" => cat(args, io),
        "echo" => {
            let end = if args.has('n') { "" } else { "\n" };
            write!(io.out, "{}{end}", args.rest.join(" ")).map_err(output)
        }
        "pwd" => match std::env::current_dir() {
            Ok(dir) => writeln!(io.out, "{}", dir.display()).map_err(output),
            Err(e) => Err(fail("find", ".", &e)),
        },
        "mkdir" => each(args, |path| {
            fs::create_dir_all(path).map_err(|e| fail("create", path, &e))
        }),
        "touch" => each(args, touch),
        "rm" => each(args, |path| remove(path, args)),
        "cp" => transfer(args, false),
        "mv" => transfer(args, true),
        "search" => search::search(args, io),
        "replace" => search::replace(args, io),
        "clear" => write!(io.out, "\x1b[H\x1b[2J\x1b[3J").map_err(output),
        _ => Err((format!("`{name}` is not a command"), 127)),
    };
    let result = result.and_then(|()| io.out.flush().map_err(output));
    match result {
        // The program after it in a pipe has seen enough.
        Err((message, _)) if message == PIPE_CLOSED => Ok(()),
        other => other,
    }
}

const PIPE_CLOSED: &str = "pipe closed";

pub fn output(e: io::Error) -> Failed {
    if e.kind() == io::ErrorKind::BrokenPipe {
        return (PIPE_CLOSED.to_owned(), 1);
    }
    (format!("cannot write: {}", reason(&e)), 1)
}

pub fn fail(what: &str, path: impl AsRef<Path>, e: &io::Error) -> Failed {
    let path = path.as_ref().display();
    (format!("cannot {what} `{path}`: {}", reason(e)), 1)
}

pub fn check_interrupt(io: &Io) -> Result<(), Failed> {
    if io.interrupt.load(Ordering::Relaxed) {
        return Err((String::new(), 130));
    }
    Ok(())
}

/// Does something with every path. Goes on after an error, and reports all.
fn each(args: &Args, mut run: impl FnMut(&str) -> Result<(), Failed>) -> Result<(), Failed> {
    if args.rest.is_empty() {
        return Err(("which file? Give at least one path".to_owned(), 2));
    }
    let failed: Vec<Failed> = args
        .rest
        .iter()
        .filter_map(|path| run(path).err())
        .collect();
    let Some((_, code)) = failed.first() else {
        return Ok(());
    };
    let messages: Vec<&str> = failed.iter().map(|(message, _)| message.as_str()).collect();
    Err((messages.join("\nerror: "), *code))
}

fn cat(args: &Args, io: &mut Io) -> Result<(), Failed> {
    let copy = |from: &mut dyn Read, name: &str, out: &mut dyn Write| {
        let mut from = BufReader::with_capacity(1 << 16, from);
        loop {
            if io.interrupt.load(Ordering::Relaxed) {
                return Err((String::new(), 130));
            }
            let bytes = from.fill_buf().map_err(|e| fail("read", name, &e))?;
            if bytes.is_empty() {
                return Ok(());
            }
            out.write_all(bytes).map_err(output)?;
            let len = bytes.len();
            from.consume(len);
        }
    };
    if let (Some(input), true) = (&mut io.input, args.rest.is_empty()) {
        return copy(input, "input", &mut io.out);
    }
    each(args, |path| {
        let mut file = fs::File::open(path).map_err(|e| fail("open", path, &e))?;
        copy(&mut file, path, &mut io.out)
    })
}

fn touch(path: &str) -> Result<(), Failed> {
    let file = fs::OpenOptions::new().create(true).append(true).open(path);
    let file = file.map_err(|e| fail("create", path, &e))?;
    let changed = file.set_modified(SystemTime::now());
    changed.map_err(|e| fail("change", path, &e))
}

fn remove(path: &str, args: &Args) -> Result<(), Failed> {
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound && args.has('f') => return Ok(()),
        Err(e) => return Err(fail("delete", path, &e)),
    };
    if !info.is_dir() {
        let gone = fs::remove_file(path);
        // On Windows, a link to a directory counts as one.
        let gone = gone.or_else(|e| {
            if info.is_symlink() {
                fs::remove_dir(path)
            } else {
                Err(e)
            }
        });
        return gone.map_err(|e| fail("delete", path, &e));
    }
    if !args.has('r') && !args.has('R') {
        return Err((format!("`{path}` is a directory: use `rm -r`"), 1));
    }
    let full = fs::canonicalize(path).map_err(|e| fail("delete", path, &e))?;
    let holds = |dir: Option<PathBuf>| {
        let dir = dir.and_then(|dir| dir.canonicalize().ok());
        dir.is_some_and(|dir| dir.starts_with(&full))
    };
    if holds(std::env::home_dir()) || holds(std::env::current_dir().ok()) {
        let message = format!("`{path}` holds your home or current directory, so it stays");
        return Err((message, 1));
    }
    fs::remove_dir_all(path).map_err(|e| fail("delete", path, &e))
}

/// Copies or moves to a new name, or into a directory.
fn transfer(args: &Args, take: bool) -> Result<(), Failed> {
    let what = if take { "move" } else { "copy" };
    let Some((target, sources)) = args.rest.split_last().filter(|(_, s)| !s.is_empty()) else {
        return Err((format!("say what to {what}, then where to"), 2));
    };
    let into = Path::new(target).is_dir();
    if sources.len() > 1 && !into {
        return Err((format!("`{target}` is not a directory"), 1));
    }
    let sources = Args {
        flags: Vec::new(),
        rest: sources.to_vec(),
    };
    each(&sources, |source| {
        let from = Path::new(source);
        let mut to = PathBuf::from(target);
        if into {
            let full = fs::canonicalize(from).map_err(|e| fail(what, source, &e))?;
            let name = from.file_name().or(full.file_name());
            to.push(name.unwrap_or_default());
        }
        let info = fs::symlink_metadata(from).map_err(|e| fail(what, source, &e))?;
        // Copying a file onto itself would empty it.
        let same = |a: &Path, b: &Path| {
            let same = fs::canonicalize(a).ok().zip(fs::canonicalize(b).ok());
            same.is_some_and(|(a, b)| a == b)
        };
        // `mv readme README`, where the system sees one name for both.
        let lower = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        let renames_case = take && from.file_name() != to.file_name() && lower(from) == lower(&to);
        if same(from, &to) && !renames_case {
            return Err((format!("`{source}` and `{}` are the same", to.display()), 1));
        }
        if info.is_dir() && inside(&to, from) {
            return Err((format!("cannot {what} `{source}` into itself"), 1));
        }
        if take {
            match fs::rename(from, &to) {
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                other => return other.map_err(|e| fail(what, source, &e)),
            }
        } else if info.is_dir() && !args.has('r') && !args.has('R') {
            return Err((format!("`{source}` is a directory: use `cp -r`"), 1));
        }
        copy(from, &to, take)?;
        if take {
            let gone = if info.is_dir() {
                fs::remove_dir_all(from)
            } else {
                fs::remove_file(from)
            };
            gone.map_err(|e| fail("delete", source, &e))?;
        }
        Ok(())
    })
}

/// Whether a path, which may not exist yet, is in a directory.
fn inside(path: &Path, dir: &Path) -> bool {
    let Ok(dir) = fs::canonicalize(dir) else {
        return false;
    };
    let path = std::path::absolute(path).unwrap_or_default();
    let exists = path.ancestors().find_map(|p| fs::canonicalize(p).ok());
    exists.is_some_and(|path| path.starts_with(dir))
}

/// `links`: copy links themselves, and not what they lead to.
fn copy(from: &Path, to: &Path, links: bool) -> Result<(), Failed> {
    let info = if links {
        fs::symlink_metadata(from)
    } else {
        fs::metadata(from)
    };
    let info = info.map_err(|e| fail("copy", from, &e))?;
    if info.is_symlink() {
        return link(from, to).map_err(|e| fail("copy", from, &e));
    }
    if !info.is_dir() {
        return fs::copy(from, to)
            .map(drop)
            .map_err(|e| fail("copy", from, &e));
    }
    if !to.is_dir() {
        fs::create_dir(to).map_err(|e| fail("create", to, &e))?;
    }
    for entry in fs::read_dir(from).map_err(|e| fail("read", from, &e))? {
        let entry = entry.map_err(|e| fail("read", from, &e))?;
        // Links inside a directory could lead anywhere, even back to it.
        copy(&entry.path(), &to.join(entry.file_name()), true)?;
    }
    Ok(())
}

#[cfg(unix)]
fn link(from: &Path, to: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)
}

#[cfg(windows)]
fn link(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    if from.is_dir() {
        std::os::windows::fs::symlink_dir(target, to)
    } else {
        std::os::windows::fs::symlink_file(target, to)
    }
}

struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
    link: bool,
}

fn ls(args: &Args, io: &mut Io) -> Result<(), Failed> {
    let all = args.has('a');
    let here = ["."];
    let paths = if args.rest.is_empty() {
        &here
    } else {
        args.rest.as_slice()
    };
    let mut files = Vec::new();
    let mut lists = Vec::new();
    for path in paths {
        let info = fs::symlink_metadata(path).map_err(|e| fail("list", path, &e))?;
        if !Path::new(path).is_dir() {
            files.push(Entry {
                name: (*path).to_owned(),
                path: path.into(),
                dir: false,
                link: info.is_symlink(),
            });
            continue;
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(path).map_err(|e| fail("list", path, &e))? {
            let entry = entry.map_err(|e| fail("list", path, &e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && !all {
                continue;
            }
            let kind = entry.file_type().map_err(|e| fail("list", path, &e))?;
            let link = kind.is_symlink();
            entries.push(Entry {
                name,
                dir: kind.is_dir() || link && entry.path().is_dir(),
                path: entry.path(),
                link,
            });
        }
        lists.push((path, entries));
    }
    let titles = paths.len() > 1;
    if !files.is_empty() {
        show(files, args, io)?;
    }
    for (path, entries) in lists {
        check_interrupt(io)?;
        if titles {
            writeln!(io.out, "{path}:").map_err(output)?;
        }
        show(entries, args, io)?;
    }
    Ok(())
}

fn show(mut entries: Vec<Entry>, args: &Args, io: &mut Io) -> Result<(), Failed> {
    entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.name.clone()));
    let colour = |entry: &Entry| match entry {
        _ if !io.terminal => ("", ""),
        Entry { link: true, .. } => ("\x1b[36m", "\x1b[0m"),
        Entry { dir: true, .. } => ("\x1b[1;34m", "\x1b[0m"),
        _ => ("", ""),
    };
    let mut text = String::new();
    // Names can hold escape codes, which the terminal must not act on.
    let name = |entry: &Entry| match io.terminal {
        true => entry.name.replace(char::is_control, "?"),
        false => entry.name.clone(),
    };
    if args.has('l') {
        let now = SystemTime::now();
        for entry in &entries {
            let info = fs::symlink_metadata(&entry.path);
            let info = info.map_err(|e| fail("list", &entry.path, &e))?;
            let size = if entry.dir {
                "-".to_owned()
            } else {
                size(info.len())
            };
            let age = info.modified().map_or(String::new(), |time| age(now, time));
            let (on, off) = colour(entry);
            text += &format!(
                "{}{size:>7} {age:>9}  {on}{}{off}",
                mode(&info),
                name(entry)
            );
            if let Ok(target) = fs::read_link(&entry.path) {
                text += &format!(" -> {}", target.display());
            }
            text.push('\n');
        }
    } else if !io.terminal || args.has('1') {
        for entry in &entries {
            let (on, off) = colour(entry);
            text += &format!("{on}{}{off}\n", name(entry));
        }
    } else {
        let names: Vec<String> = entries.iter().map(&name).collect();
        let width = names.iter().map(|n| n.width()).max().unwrap_or(0) + 2;
        let screen = crossterm::terminal::size().map_or(80, |(cols, _)| usize::from(cols));
        let columns = (screen / width).max(1);
        let rows = entries.len().div_ceil(columns);
        for row in 0..rows {
            for at in (row..entries.len()).step_by(rows) {
                let (on, off) = colour(&entries[at]);
                let pad = if at + rows < entries.len() {
                    width - names[at].width()
                } else {
                    0
                };
                text += &format!("{on}{}{off}{:pad$}", names[at], "");
            }
            text.push('\n');
        }
    }
    io.out.write_all(text.as_bytes()).map_err(output)
}

#[cfg(unix)]
fn mode(info: &fs::Metadata) -> String {
    let mode = std::os::unix::fs::PermissionsExt::mode(&info.permissions());
    let kind = match info.file_type() {
        t if t.is_dir() => 'd',
        t if t.is_symlink() => 'l',
        _ => '-',
    };
    let bits = "rwxrwxrwx".chars().enumerate();
    let bits = bits.map(|(i, c)| if mode & (0o400 >> i) != 0 { c } else { '-' });
    std::iter::once(kind).chain(bits).chain([' ']).collect()
}

#[cfg(not(unix))]
fn mode(info: &fs::Metadata) -> String {
    let kind = if info.is_dir() { 'd' } else { '-' };
    let write = if info.permissions().readonly() {
        '-'
    } else {
        'w'
    };
    format!("{kind}{write} ")
}

fn size(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "K", "M", "G"] {
        if size < 1000.0 {
            let places = usize::from(unit != "B" && size < 10.0);
            return format!("{size:.places$}{unit}");
        }
        size /= 1024.0;
    }
    format!("{size:.1}T")
}

fn age(now: SystemTime, time: SystemTime) -> String {
    let Ok(age) = now.duration_since(time) else {
        return "future".to_owned();
    };
    let seconds = age.as_secs();
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86_400 => format!("{}h ago", seconds / 3600),
        86_400..31_536_000 => format!("{}d ago", seconds / 86_400),
        _ => format!("{}y ago", seconds / 31_536_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a command in a new directory, and returns its output.
    fn run_in(dir: &Path, name: &str, args: &[&str]) -> Result<String, String> {
        let full = |arg: &&str| match arg.strip_prefix('@') {
            Some(path) => dir.join(path).display().to_string(),
            None => (*arg).to_owned(),
        };
        let args: Vec<String> = args.iter().map(full).collect();
        let args = parse(name, &args).expect("known")?;
        let (mut read, write) = io::pipe().expect("pipe");
        let mut io = Io {
            input: None,
            out: Box::new(write),
            terminal: false,
            interrupt: &AtomicBool::new(false),
        };
        let result = run(name, &args, &mut io);
        drop(io);
        let mut text = String::new();
        read.read_to_string(&mut text).expect("text");
        result.map(|()| text).map_err(|(message, _)| message)
    }

    #[test]
    fn manages_files_safely() {
        let dir = std::env::temp_dir().join(format!("rsh-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).expect("temporary directory");
        let run = |name: &str, args: &[&str]| run_in(&dir, name, args);
        let bad = |name: &str, args: &[&str], message: &str| {
            let found = run(name, args).expect_err(message);
            assert!(found.contains(message), "{found}");
        };
        run("mkdir", &["@a/b"]).expect("mkdir");
        fs::write(dir.join("a/x"), "text").expect("write");

        bad("cp", &["@a/x", "@a/x"], "are the same");
        bad("cp", &["@a/x", "@a"], "are the same");
        bad("cp", &["@a", "@c"], "use `cp -r`");
        bad("cp", &["-r", "@a", "@a/b/c"], "into itself");
        bad("mv", &["@a", "@a/b"], "into itself");
        bad("rm", &["@a"], "use `rm -r`");
        bad("rm", &["@none"], "cannot delete");
        bad("rm", &["-z", "@a"], "does not know the option `-z`");
        assert_eq!(run("cat", &["@a/x"]), Ok("text".to_owned()));

        run("cp", &["-r", "@a", "@c"]).expect("cp");
        run("mv", &["@c/x", "@c/b"]).expect("mv");
        assert_eq!(run("cat", &["@c/b/x", "@a/x"]), Ok("texttext".to_owned()));
        assert_eq!(run("ls", &["@"]), Ok("a\nc\n".to_owned()));
        run("rm", &["-rf", "@c", "@none"]).expect("rm");
        assert_eq!(run("ls", &["@"]), Ok("a\n".to_owned()));

        run("replace", &["-F", "ex", "oas", "@a/x"]).expect("replace");
        let found = run("search", &["o.s", "@a"]).expect("search");
        assert!(found.ends_with("x:1: toast\n"), "{found}");
        assert_eq!(run("search", &["none", "@a"]), Err(String::new()));
        fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn refuses_to_delete_where_you_are() {
        let here = std::env::current_dir().expect("a directory");
        let result = run_in(&here, "rm", &["-r", "@.."]);
        assert!(result.is_err_and(|e| e.contains("so it stays")));
    }
}
