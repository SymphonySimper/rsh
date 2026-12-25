//! The programs on `PATH`, by their names.

#![expect(clippy::disallowed_methods, reason = "only read in threads")]

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use rsh_core::{SCRIPT, facts};

#[derive(Default)]
pub struct Programs {
    /// What is in each directory of `PATH`, and when it last changed.
    dirs: HashMap<PathBuf, (Option<SystemTime>, Vec<String>)>,
}

impl Programs {
    pub fn all(&mut self) -> BTreeSet<String> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let extensions = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE".to_owned())
            .to_lowercase();
        let windows = facts::os() == "windows";
        let mut all = BTreeSet::new();
        for dir in std::env::split_paths(&path) {
            let changed = dir.metadata().and_then(|m| m.modified()).ok();
            let known = self.dirs.entry(dir.clone()).or_default();
            if known.0 != changed || changed.is_none() {
                let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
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
                *known = (changed, names.collect());
            }
            all.extend(known.1.iter().cloned());
        }
        all
    }
}
