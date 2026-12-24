//! Finds files by pattern: `*`, `?`, and `**` for any depth.

#![expect(
    clippy::disallowed_methods,
    reason = "a script or a command asked for these files"
)]

use std::fs;
use std::io;
use std::path::{MAIN_SEPARATOR, Path, is_separator};

/// Returns matching paths in order. Hidden files only match a pattern that
/// starts with `.`.
pub fn find(pattern: &str) -> io::Result<Vec<String>> {
    let root_len = pattern.len() - pattern.trim_start_matches(is_separator).len();
    let parts: Vec<&str> = pattern[root_len..].split(is_separator).collect();
    let mut found = Vec::new();
    walk(&pattern[..root_len], &parts, &mut found)?;
    found.sort();
    found.dedup();
    Ok(found)
}

fn walk(dir: &str, parts: &[&str], found: &mut Vec<String>) -> io::Result<()> {
    let Some((part, rest)) = parts.split_first() else {
        return Ok(());
    };
    if !part.contains(['*', '?']) {
        let path = format!("{dir}{part}");
        if rest.is_empty() {
            if Path::new(&path).symlink_metadata().is_ok() {
                found.push(path);
            }
            return Ok(());
        }
        return walk(&format!("{path}{MAIN_SEPARATOR}"), rest, found);
    }
    if *part == "**" {
        walk(dir, if rest.is_empty() { &["*"] } else { rest }, found)?;
    }
    let entries = match fs::read_dir(if dir.is_empty() { "." } else { dir }) {
        Ok(entries) => entries,
        // Not a directory after all, so nothing in it matches.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !part.starts_with('.') {
            continue;
        }
        let path = format!("{dir}{name}");
        if *part == "**" {
            // Links could lead back here, so do not follow them.
            if entry.file_type()?.is_dir() {
                walk(&format!("{path}{MAIN_SEPARATOR}"), parts, found)?;
            }
        } else if matches(part.as_bytes(), name.as_bytes()) {
            if rest.is_empty() {
                found.push(path);
            } else if Path::new(&path).is_dir() {
                walk(&format!("{path}{MAIN_SEPARATOR}"), rest, found)?;
            }
        }
    }
    Ok(())
}

/// Matches one name. On a mismatch, only the last `*` needs to try again.
fn matches(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(b'?') => {
                p += 1;
                n += 1;
                // `?` stands for a whole character, which may be many bytes.
                while name.get(n).is_some_and(|b| b & 0xC0 == 0x80) {
                    n += 1;
                }
            }
            Some(c) if *c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    p = at + 1;
                    n = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn matches_names() {
        let check = |pattern: &str, name: &str| matches(pattern.as_bytes(), name.as_bytes());
        assert!(check("*.rs", "main.rs"));
        assert!(check("a*b*c", "a-b-b-c"));
        assert!(check("?.txt", "é.txt"));
        assert!(check("*", ""));
        assert!(!check("*.rs", "main.rsx"));
        assert!(!check("a?", "a"));
    }
}
