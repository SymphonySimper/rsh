//! Directories the shell remembers, for `z`.
//!
//! `cd` and `z` add every directory they enter. The file has one path on each
//! line. How often or when a directory was used is not kept, on purpose: the
//! same words must lead to the same place next week.

use std::io;
use std::path::{Path, PathBuf};

use crate::store;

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
    pub fn load(&self) -> io::Result<Vec<String>> {
        Ok(parse(&store::read(&self.file)?))
    }

    /// Remembers a directory, unless it is known already.
    pub fn add(&self, path: &Path) -> io::Result<()> {
        let path = path.to_str().filter(|p| !p.contains(['\n', '\t']));
        let path = path.ok_or_else(|| io::Error::other("this path cannot be remembered"))?;
        if self.load()?.iter().any(|dir| dir == path) {
            return Ok(());
        }
        store::change(&self.file, |text| {
            let mut dirs = parse(text);
            // Another shell may have been faster.
            dirs.retain(|dir| dir != path);
            dirs.push(path.to_owned());
            Some(dirs.join("\n") + "\n")
        })
    }

    pub fn remove(&self, path: &str) -> io::Result<()> {
        store::change(&self.file, |text| {
            let mut dirs = parse(text);
            dirs.retain(|dir| dir != path);
            Some(dirs.iter().map(|dir| format!("{dir}\n")).collect())
        })
    }
}

/// Directories that contain all terms in order, ignoring case: the shortest
/// path first, and by the alphabet where they are equally long.
pub fn matching(dirs: Vec<String>, terms: &[String]) -> Vec<String> {
    let terms: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
    let mut found = dirs;
    found.retain(|dir| {
        let path = dir.to_lowercase();
        let mut rest = path.as_str();
        terms.iter().all(|term| {
            let at = rest.find(term.as_str());
            rest = at.map_or("", |at| &rest[at + term.len()..]);
            at.is_some()
        })
    });
    found.sort_by_cached_key(|dir| (dir.chars().count(), dir.to_lowercase(), dir.clone()));
    found
}

fn parse(text: &str) -> Vec<String> {
    // Files from before had numbers in front of the path.
    let paths = text.lines().filter_map(|line| line.rsplit('\t').next());
    let paths = paths.filter(|path| !path.is_empty());
    paths.map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_the_shortest_first() {
        let find = |terms: &str| {
            let dirs = [
                "/w/shop-new",
                "/w/Shop-api",
                "/w/shop",
                "/w/shop/api",
                "/w/é/shop",
            ];
            let terms: Vec<String> = terms.split_whitespace().map(str::to_owned).collect();
            matching(dirs.map(str::to_owned).to_vec(), &terms)
        };
        let all = [
            "/w/shop",
            "/w/é/shop",
            "/w/Shop-api",
            "/w/shop-new",
            "/w/shop/api",
        ];
        assert_eq!(find("shop"), all);
        assert_eq!(find(""), all);
        assert_eq!(find("shop api"), ["/w/Shop-api", "/w/shop/api"]);
        assert!(find("api shop").is_empty());
    }

    #[test]
    fn reads_older_files() {
        let text = "2\t7\twork\t/srv/a b\n2\t7\t/srv/c\n/srv/d\n";
        assert_eq!(parse(text), ["/srv/a b", "/srv/c", "/srv/d"]);
    }
}
