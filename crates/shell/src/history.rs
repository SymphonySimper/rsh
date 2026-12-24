//! Lines typed earlier. The file has one on each row, after the time and the
//! directory it was run in.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::files::age;
use crate::later::Later;
use crate::prompt::shorten_home;
use crate::store;

const LIMIT: usize = 10_000;

pub struct History {
    file: PathBuf,
    /// Oldest first, each only once.
    entries: Vec<String>,
    /// Those of earlier shells, while the file is still being read.
    coming: Option<Receiver<Vec<String>>>,
}

fn file(data: &Path) -> PathBuf {
    data.join("history.txt")
}

impl History {
    /// Reads the file in another thread, so that the prompt need not wait.
    pub fn open(data: &Path) -> Self {
        let file = file(data);
        let (sender, coming) = channel();
        let from = file.clone();
        std::thread::spawn(move || sender.send(load(&from)));
        Self {
            coming: Some(coming),
            ..Self::empty(file)
        }
    }

    /// Without any lines.
    pub fn empty(file: PathBuf) -> Self {
        Self {
            file,
            entries: Vec::new(),
            coming: None,
        }
    }

    pub fn is_coming(&self) -> bool {
        self.coming.is_some()
    }

    /// Takes the earlier lines if they are there by then.
    pub fn receive(&mut self, limit: Duration) {
        let Some(coming) = &self.coming else { return };
        match coming.recv_timeout(limit) {
            Ok(mut earlier) => {
                earlier.retain(|line| !self.entries.contains(line));
                earlier.append(&mut self.entries);
                self.entries = earlier;
                self.coming = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.coming = None,
        }
    }

    /// Lines that start with a space are not kept, as they may hold secrets.
    pub fn add(&mut self, line: &str, later: &Later) {
        if line.starts_with(' ') || line.trim().is_empty() {
            return;
        }
        if self.entries.last().is_none_or(|last| last != line) {
            self.entries.retain(|entry| entry != line);
            self.entries.push(line.to_owned());
        }
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let time = time.map_or(0, |time| time.as_secs());
        let dir = std::env::current_dir().unwrap_or_default();
        let dir = encode(&dir.to_string_lossy()).replace('\t', "\\t");
        let row = format!("{time}\t{dir}\t{}\n", encode(line));
        let file = self.file.clone();
        later.run(move || {
            store::append(&file, &row).map_err(|e| format!("cannot save history: {e}"))
        });
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// The latest entry that continues this text.
    pub fn suggest(&self, text: &str) -> Option<&str> {
        let mut recent = self.entries.iter().rev();
        let found = recent.find(|entry| entry.len() > text.len() && entry.starts_with(text));
        found.filter(|_| !text.is_empty()).map(String::as_str)
    }
}

fn load(file: &Path) -> Vec<String> {
    let text = store::read(file).unwrap_or_default();
    if text.bytes().filter(|b| *b == b'\n').count() > 2 * LIMIT {
        // Only slower next time if it fails.
        let _ = store::change(file, |text| {
            let rows = latest(text).into_iter();
            Some(rows.map(|(row, _)| format!("{row}\n")).collect())
        });
    }
    let rows = latest(&text).into_iter();
    rows.map(|(_, line)| decode(line)).collect()
}

/// What `history` shows: each line once, or every time one was run, with when
/// and where.
pub fn show(data: &Path, details: bool) -> io::Result<String> {
    let text = store::read(&file(data))?;
    if !details {
        let rows = latest(&text).into_iter();
        return Ok(rows.map(|(_, line)| decode(line) + "\n").collect());
    }
    let now = SystemTime::now();
    let mut out = String::new();
    for row in text.lines() {
        let (known, line) = split(row);
        let (when, dir) = match known {
            Some((time, dir)) => (
                age(
                    now,
                    UNIX_EPOCH + Duration::from_secs(time.parse().unwrap_or(0)),
                ),
                shorten_home(Path::new(&decode(dir))),
            ),
            None => ("?".to_owned(), "?".to_owned()),
        };
        // On one row each, so that `history -l | search` shows all of it.
        let line = decode(line).replace('\n', " ↵ ");
        out += &format!("{when:>8}  {dir}  {line}\n");
    }
    Ok(out)
}

/// The latest row for each line, oldest first, and where the line starts.
fn latest(text: &str) -> Vec<(&str, &str)> {
    let mut seen = HashSet::new();
    let recent = text.lines().rev().map(|row| (row, split(row).1));
    let recent = recent.filter(|(_, line)| seen.insert(*line));
    let mut rows: Vec<_> = recent.take(LIMIT).collect();
    rows.reverse();
    rows
}

/// Takes a row apart. Those from before have only the line.
fn split(row: &str) -> (Option<(&str, &str)>, &str) {
    let digits = row.bytes().take_while(u8::is_ascii_digit).count();
    let known = || {
        let rest = row[digits..].strip_prefix('\t').filter(|_| digits >= 10)?;
        let (dir, line) = rest.split_once('\t')?;
        Some((Some((&row[..digits], dir)), line))
    };
    known().unwrap_or((None, row))
}

fn encode(line: &str) -> String {
    line.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "")
}

fn decode(line: &str) -> String {
    if !line.contains('\\') {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_any_line() {
        for line in ["a\\nb", "a\nb", "\\", "C:\\new"] {
            assert_eq!(decode(&encode(line)), line);
            assert!(!encode(line).contains('\n'));
        }
    }

    #[test]
    fn reads_rows_with_and_without_a_time() {
        let text = "ls\n1798042412\t/a b\tcargo\ttest\nls -l\n1798042413\t/c\tls\n";
        let rows: Vec<_> = latest(text)
            .into_iter()
            .map(|(row, _)| split(row))
            .collect();
        let first = (Some(("1798042412", "/a b")), "cargo\ttest");
        assert_eq!(
            rows,
            [first, (None, "ls -l"), (Some(("1798042413", "/c")), "ls")]
        );
        assert_eq!(split("12\ta\tb"), (None, "12\ta\tb"));
    }
}
