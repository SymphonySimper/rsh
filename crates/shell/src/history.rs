//! Lines typed earlier, kept in a file with one entry per line.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::later::Later;

const LIMIT: usize = 10_000;

pub struct History {
    file: PathBuf,
    /// Oldest first, each only once.
    entries: Vec<String>,
}

impl History {
    pub fn load(data: &Path) -> Self {
        let file = data.join("history.txt");
        let bytes = fs::read(&file).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let total = text.lines().count();
        let mut seen = HashSet::new();
        let recent = text.lines().rev().filter(|line| seen.insert(*line));
        let mut entries: Vec<String> = recent.take(LIMIT).map(decode).collect();
        entries.reverse();
        let history = Self { file, entries };
        if total > 2 * LIMIT {
            // Only slower next time if it fails.
            let _ = history.rewrite();
        }
        history
    }

    fn rewrite(&self) -> io::Result<()> {
        let lines: String = self.entries.iter().map(|e| encode(e) + "\n").collect();
        let new = self
            .file
            .with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&new, lines)?;
        fs::rename(new, &self.file)
    }

    /// Lines that start with a space are not kept, as they may hold secrets.
    pub fn add(&mut self, line: &str, later: &Later) {
        if line.starts_with(' ') || line.trim().is_empty() {
            return;
        }
        if self.entries.last().is_some_and(|last| last == line) {
            return;
        }
        self.entries.retain(|entry| entry != line);
        self.entries.push(line.to_owned());
        let (file, text) = (self.file.clone(), encode(line) + "\n");
        later.run(move || append(&file, &text).map_err(|e| format!("cannot save history: {e}")));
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

fn append(file: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    // One write, so that shells running side by side do not mix lines.
    options.open(file)?.write_all(text.as_bytes())
}

fn encode(line: &str) -> String {
    line.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "")
}

fn decode(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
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
}
