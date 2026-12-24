//! Finding and replacing text.

#![expect(
    clippy::disallowed_methods,
    reason = "the user ran a command for these files"
)]

use std::borrow::Cow;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use regex_lite::{Regex, RegexBuilder, escape};
use rsh_core::Failed;

use crate::files::{Args, Io, check_interrupt, fail, output};

/// Files with a zero byte near the start are not text.
const PROBE: usize = 8192;

struct Pattern {
    regex: Regex,
    /// Exact text to look for first, which is much faster.
    exact: Option<String>,
}

impl Pattern {
    fn new(text: &str, args: &Args) -> Result<Self, Failed> {
        let plain = args.has('F') || escape(text) == text;
        let source = if plain { escape(text) } else { text.to_owned() };
        let regex = RegexBuilder::new(&source)
            .case_insensitive(args.has('i'))
            .multi_line(true)
            .build()
            .map_err(|e| (format!("`{text}` is not a valid pattern: {e}"), 2))?;
        let exact = (plain && !args.has('i')).then(|| text.to_owned());
        Ok(Self { regex, exact })
    }

    fn is_in(&self, text: &str) -> bool {
        match &self.exact {
            Some(exact) => text.contains(exact.as_str()),
            None => self.regex.is_match(text),
        }
    }
}

pub fn search(args: &Args, io: &mut Io) -> Result<(), Failed> {
    let Some((pattern, paths)) = args.rest.split_first() else {
        return Err(("say what to search for".to_owned(), 2));
    };
    let pattern = Pattern::new(pattern, args)?;
    let mut found = false;
    if let (Some(input), []) = (io.input.take(), paths) {
        for line in BufReader::new(input).split(b'\n') {
            check_interrupt(io)?;
            let line = line.map_err(|e| fail("read", "input", &e))?;
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches('\r');
            if pattern.is_in(line) {
                found = true;
                writeln!(io.out, "{}", mark(line, &pattern, io.terminal)).map_err(output)?;
            }
        }
    } else {
        let paths = if paths.is_empty() { &["."] } else { paths };
        for path in paths {
            fs::metadata(path).map_err(|e| fail("search", path, &e))?;
            walk(Path::new(path), args, &pattern, io, &mut found)?;
        }
    }
    // As with `grep`, finding nothing counts as a failure.
    if found {
        Ok(())
    } else {
        Err((String::new(), 1))
    }
}

fn walk(
    path: &Path,
    args: &Args,
    pattern: &Pattern,
    io: &mut Io,
    found: &mut bool,
) -> Result<(), Failed> {
    check_interrupt(io)?;
    if path.is_dir() {
        // Directories that cannot be read are skipped, like binary files.
        let Ok(entries) = fs::read_dir(path) else {
            return Ok(());
        };
        let mut inside: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_link = entry.file_type().is_ok_and(|t| t.is_symlink());
            let hidden = name.to_string_lossy().starts_with('.');
            // Build output, which marks itself with this file.
            let made = name == "node_modules" || entry.path().join("CACHEDIR.TAG").exists();
            if !hidden && !made && !is_link {
                inside.push(entry.path());
            }
        }
        inside.sort();
        return inside
            .iter()
            .try_for_each(|path| walk(path, args, pattern, io, found));
    }
    // Reading a device could take forever.
    let text = path.is_file().then(|| read_text(path)).flatten();
    let Some(text) = text else {
        return Ok(());
    };
    if !pattern.is_in(&text) {
        return Ok(());
    }
    let name = path.strip_prefix(".").unwrap_or(path).display();
    let (on, off) = if io.terminal {
        ("\x1b[35m", "\x1b[0m")
    } else {
        ("", "")
    };
    if args.has('l') {
        *found = true;
        return writeln!(io.out, "{on}{name}{off}").map_err(output);
    }
    for (number, line) in text.lines().enumerate() {
        if pattern.is_in(line) {
            *found = true;
            let line = mark(line, pattern, io.terminal);
            writeln!(io.out, "{on}{name}{off}:{}: {line}", number + 1).map_err(output)?;
        }
    }
    Ok(())
}

fn read_text(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(PROBE as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.contains(&0) {
        return None;
    }
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8(bytes);
    Some(text.unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// Shows what matched in colour.
fn mark<'a>(line: &'a str, pattern: &Pattern, terminal: bool) -> Cow<'a, str> {
    if !terminal {
        return line.into();
    }
    let line: Cow<str> = match line.contains(|c: char| c.is_control() && c != '\t') {
        true => line
            .replace(|c: char| c.is_control() && c != '\t', "?")
            .into(),
        false => line.into(),
    };
    let marked = pattern.regex.replace_all(&line, "\x1b[1;31m${0}\x1b[0m");
    marked.into_owned().into()
}

pub fn replace(args: &Args, io: &mut Io) -> Result<(), Failed> {
    let [pattern, new, paths @ ..] = args.rest.as_slice() else {
        return Err(("say what to replace, then with what".to_owned(), 2));
    };
    let pattern = Pattern::new(pattern, args)?;
    let change = |text: &str| match args.has('F') {
        true => pattern
            .regex
            .replace_all(text, regex_lite::NoExpand(new))
            .into_owned(),
        false => pattern.regex.replace_all(text, *new).into_owned(),
    };
    if paths.is_empty() {
        let Some(mut input) = io.input.take() else {
            return Err(("say which files to change".to_owned(), 2));
        };
        let mut text = String::new();
        let read = input.read_to_string(&mut text);
        read.map_err(|e| fail("read", "input", &e))?;
        return io.out.write_all(change(&text).as_bytes()).map_err(output);
    }
    for path in paths {
        check_interrupt(io)?;
        // Changing only part of a file that is not text would damage it.
        let text = fs::read_to_string(path).map_err(|e| fail("read", path, &e))?;
        let count = pattern.regex.find_iter(&text).count();
        if count > 0 {
            fs::write(path, change(&text)).map_err(|e| fail("write", path, &e))?;
        }
        writeln!(io.out, "{path}: {count} replaced").map_err(output)?;
    }
    Ok(())
}
