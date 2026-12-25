//! The programs on `PATH`, by their names.
//!
//! Finding them reads whole directories, which any drive can make slow, so it
//! happens in threads. Everyone else gets those of the last time at once.

#![expect(clippy::disallowed_methods, reason = "only read in threads")]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::ops::Bound;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use rsh_core::{SCRIPT, facts};

use crate::highlight::Known;

pub type Names = Arc<BTreeSet<String>>;

/// What is in a directory, and when it last changed.
type Dir = (Option<SystemTime>, Vec<String>);

/// Where programs are, also if the user has changed that.
pub fn search_path(env: &BTreeMap<String, String>) -> String {
    let own = env.get("PATH").cloned();
    own.or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default()
}

#[derive(Clone, Default)]
pub struct Programs(Arc<Shared>);

#[derive(Default)]
struct Shared {
    dirs: Mutex<HashMap<PathBuf, Dir>>,
    /// All names, and the `PATH` that they are from.
    known: Mutex<Option<(String, Names)>>,
    busy: AtomicBool,
}

impl Programs {
    /// Those of the last time. Nothing until there was one.
    pub fn known(&self) -> Option<Names> {
        let known = lock(&self.0.known);
        known.as_ref().map(|(_, names)| Arc::clone(names))
    }

    /// Whether there was one with this name, the last time.
    pub fn knows(&self, name: &str) -> Known {
        let Some(names) = self.known() else {
            return Known::Unsure;
        };
        if facts::os() == "windows" {
            // `Git.EXE` is `git` there, so the order does not help.
            let start = |other: &&String| {
                let start = other.get(..name.len());
                start.is_some_and(|start| start.eq_ignore_ascii_case(name))
            };
            return match names.iter().filter(start).map(String::len).min() {
                Some(len) if len == name.len() => Known::Yes,
                Some(_) => Known::Start,
                None if name.contains('.') => Known::Unsure,
                None => Known::No,
            };
        }
        let from = (Bound::Included(name), Bound::Unbounded);
        match names.range::<str, _>(from).next() {
            Some(next) if next == name => Known::Yes,
            Some(next) if next.starts_with(name) => Known::Start,
            _ => Known::No,
        }
    }

    /// Looks again in a thread, unless one is still at it.
    pub fn refresh(&self, path: &str) {
        if self.0.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let (this, path) = (self.clone(), path.to_owned());
        let look = move || {
            this.read(&path);
            this.0.busy.store(false, Ordering::Release);
        };
        if std::thread::Builder::new().spawn(look).is_err() {
            self.0.busy.store(false, Ordering::Release);
        }
    }

    /// Those that are there now. Only call this in a thread.
    pub fn read(&self, path: &str) -> Names {
        let extensions = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE".to_owned())
            .to_lowercase();
        // Waits for a thread that is still reading, which is never slower
        // than starting over.
        let mut dirs = lock(&self.0.dirs);
        let mut same = true;
        let all: Vec<PathBuf> = std::env::split_paths(path).collect();
        for dir in &all {
            let changed = dir.metadata().and_then(|m| m.modified()).ok();
            if dirs.get(dir).is_none_or(|(time, _)| *time != changed) {
                dirs.insert(dir.clone(), (changed, programs_in(dir, &extensions)));
                same = false;
            }
        }
        if let Some((from, names)) = &*lock(&self.0.known)
            && same
            && from == path
        {
            return Arc::clone(names);
        }
        let names = all.iter().filter_map(|dir| dirs.get(dir));
        let names: BTreeSet<String> = names.flat_map(|(_, names)| names).cloned().collect();
        let names = Arc::new(names);
        *lock(&self.0.known) = Some((path.to_owned(), Arc::clone(&names)));
        names
    }
}

fn programs_in(dir: &PathBuf, extensions: &str) -> Vec<String> {
    let windows = facts::os() == "windows";
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let names = entries.filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let parts = name.rsplit_once('.');
        if let Some((stem, SCRIPT)) = parts {
            return Some(stem.to_owned());
        }
        if !windows {
            return Some(name);
        }
        let (stem, extension) = parts?;
        let extension = format!(".{}", extension.to_lowercase());
        let runs = extensions.split(';').any(|known| known == extension);
        runs.then(|| stem.to_owned())
    });
    names.collect()
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere at worst left something out.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_new_programs() {
        let dir = std::env::temp_dir().join(format!("rsh-programs-{}", std::process::id()));
        fs::create_dir_all(dir.join("more")).expect("directories");
        let path = |dirs: &[PathBuf]| {
            let path = std::env::join_paths(dirs).expect("a path");
            path.into_string().expect("text")
        };
        let (one, both) = (
            path(std::slice::from_ref(&dir)),
            path(&[dir.clone(), dir.join("more")]),
        );
        let programs = Programs::default();
        assert!(programs.known().is_none());
        assert!(!programs.read(&one).contains("greet"));
        fs::write(dir.join("greet.rsh"), "").expect("a script");
        assert!(programs.read(&one).contains("greet"));
        fs::write(dir.join("more/other.rsh"), "").expect("a script");
        assert!(!programs.read(&one).contains("other"));
        let all = programs.read(&both);
        assert!(all.contains("other") && all.contains("greet"));
        // Nothing has changed, so nothing is put together again.
        assert!(Arc::ptr_eq(&all, &programs.read(&both)));
        assert!(Arc::ptr_eq(&all, &programs.known().expect("a list")));
        let knows = |name: &str| programs.knows(name);
        assert_eq!(knows("other"), Known::Yes);
        assert_eq!((knows("oth"), knows("othr")), (Known::Start, Known::No));
        fs::remove_dir_all(&dir).expect("removed");
    }
}
