//! Directories the shell remembers, for `z`.
//!
//! `cd` records every directory it enters. `mark` gives one a name, which `z`
//! tries first. The file has a line for each: visits, time, name and path.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// Beyond this, the least used are forgotten.
const LIMIT: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Dir {
    visits: u32,
    last: u64,
    pub name: Option<String>,
    pub path: String,
}

#[derive(Clone)]
pub struct Dirs {
    file: PathBuf,
}

/// Where the shell keeps its own files.
pub fn data_dir() -> PathBuf {
    let set = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = set("RSH_DATA") {
        return dir;
    }
    let base = if cfg!(windows) {
        set("LOCALAPPDATA")
    } else {
        set("XDG_DATA_HOME").or_else(|| Some(std::env::home_dir()?.join(".local/share")))
    };
    base.unwrap_or_default().join("rsh")
}

impl Dirs {
    pub fn new(data: &Path) -> Self {
        Self {
            file: data.join("dirs.txt"),
        }
    }

    /// Reads the file each time, as another shell may have changed it.
    pub fn load(&self) -> Vec<Dir> {
        let text = fs::read_to_string(&self.file).unwrap_or_default();
        text.lines().filter_map(parse).collect()
    }

    fn save(&self, dirs: &mut Vec<Dir>) -> io::Result<()> {
        if dirs.len() > LIMIT {
            let now = now();
            dirs.sort_by_key(|d| (d.name.is_none(), std::cmp::Reverse(score(d, now))));
            dirs.truncate(LIMIT);
        }
        let mut text = String::new();
        for dir in dirs {
            let name = dir.name.as_deref().unwrap_or_default();
            text += &format!("{}\t{}\t{name}\t{}\n", dir.visits, dir.last, dir.path);
        }
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        // Write beside it and rename, so that nobody reads half a file.
        let new = self
            .file
            .with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&new, text)?;
        fs::rename(&new, &self.file)
    }

    fn update(&self, path: &Path, change: impl FnOnce(&mut Dir)) -> io::Result<()> {
        let path = path.to_str().filter(|p| !p.contains(['\n', '\t']));
        let path = path.ok_or_else(|| io::Error::other("this path cannot be remembered"))?;
        let mut dirs = self.load();
        let at = dirs.iter().position(|d| d.path == path).unwrap_or_else(|| {
            dirs.push(Dir {
                visits: 0,
                last: 0,
                name: None,
                path: path.to_owned(),
            });
            dirs.len() - 1
        });
        change(&mut dirs[at]);
        self.save(&mut dirs)
    }

    pub fn visit(&self, path: &Path) -> io::Result<()> {
        self.update(path, |dir| {
            dir.visits = dir.visits.saturating_add(1);
            dir.last = now();
        })
    }

    pub fn mark(&self, path: &Path, name: &str) -> io::Result<()> {
        if name.is_empty() || name.contains(char::is_whitespace) || name.contains(['/', '\\']) {
            return Err(io::Error::other("a mark is one word, without slashes"));
        }
        self.unmark(name)?;
        self.update(path, |dir| dir.name = Some(name.to_owned()))
    }

    /// Returns whether there was such a mark.
    pub fn unmark(&self, name: &str) -> io::Result<bool> {
        let mut dirs = self.load();
        let Some(dir) = dirs.iter_mut().find(|d| d.name.as_deref() == Some(name)) else {
            return Ok(false);
        };
        dir.name = None;
        self.save(&mut dirs)?;
        Ok(true)
    }

    /// Finds the best directory for some terms, forgetting any that are gone.
    pub fn find(&self, terms: &[String], here: &Path) -> io::Result<Option<String>> {
        let mut dirs = self.load();
        let before = dirs.len();
        let found = loop {
            let Some(best) = matching(&dirs, terms, here).first().map(|d| d.path.clone()) else {
                break None;
            };
            if Path::new(&best).is_dir() {
                break Some(best);
            }
            dirs.retain(|d| d.path != best);
        };
        if dirs.len() < before {
            self.save(&mut dirs)?;
        }
        Ok(found)
    }
}

/// Directories that contain all terms in order, ignoring case, best first.
pub fn matching<'a>(dirs: &'a [Dir], terms: &[String], here: &Path) -> Vec<&'a Dir> {
    let terms: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
    let now = now();
    let mut found: Vec<_> = dirs
        .iter()
        .filter_map(|dir| {
            let marked = match (dir.name.as_deref(), terms.as_slice()) {
                (Some(name), [term]) => name.to_lowercase() == *term,
                _ => false,
            };
            let path = dir.path.to_lowercase();
            let mut from = 0;
            for term in &terms {
                match path[from..].find(term.as_str()) {
                    Some(at) => from += at + term.len(),
                    None if marked => break,
                    None => return None,
                }
            }
            // `z src` means a directory called that, not one somewhere in it.
            let last = path.rsplit(['/', '\\']).next().unwrap_or_default();
            let ends = terms
                .last()
                .is_some_and(|term| last.contains(term.as_str()));
            // Going where you already are is never what you want.
            let elsewhere = Path::new(&dir.path) != here;
            Some(((marked, elsewhere, ends, score(dir, now)), dir))
        })
        .collect();
    found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    found.into_iter().map(|(_, dir)| dir).collect()
}

/// Often and recently visited directories score higher.
fn score(dir: &Dir, now: u64) -> u64 {
    let weight = match now.saturating_sub(dir.last) {
        age if age < HOUR => 16,
        age if age < DAY => 8,
        age if age < 7 * DAY => 2,
        _ => 1,
    };
    u64::from(dir.visits) * weight
}

fn parse(line: &str) -> Option<Dir> {
    let mut parts = line.splitn(4, '\t');
    Some(Dir {
        visits: parts.next()?.parse().ok()?,
        last: parts.next()?.parse().ok()?,
        name: parts.next().filter(|n| !n.is_empty()).map(str::to_owned),
        path: parts.next()?.to_owned(),
    })
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(visits: u32, name: &str, path: &str) -> Dir {
        parse(&format!("{visits}\t0\t{name}\t{path}")).expect("valid")
    }

    #[test]
    fn ranks_matches() {
        let dirs = [
            dir(9, "", "/home/me/src/old"),
            dir(2, "", "/home/me/src"),
            dir(1, "old", "/srv/archive"),
            dir(5, "", "/home/me/Work/api"),
        ];
        let find = |terms: &str| {
            let terms: Vec<String> = terms.split(' ').map(str::to_owned).collect();
            let found = matching(&dirs, &terms, Path::new("/x"));
            found.first().map(|d| d.path.as_str())
        };
        assert_eq!(find("src"), Some("/home/me/src"));
        assert_eq!(find("old"), Some("/srv/archive"));
        assert_eq!(find("work api"), Some("/home/me/Work/api"));
        assert_eq!(find("api work"), None);
    }
}
