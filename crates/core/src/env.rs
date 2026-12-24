//! The variables of a script, and the programs that it ran.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::commands::{find_program, runs};

/// The variables that a script has set, and where the programs are that it ran.
#[derive(Default)]
pub struct Env {
    vars: BTreeMap<String, String>,
    /// For the `PATH` of now. Programs that are missing are not in here, as the
    /// script may be about to install them.
    found: RefCell<BTreeMap<String, PathBuf>>,
}

impl From<BTreeMap<String, String>> for Env {
    fn from(vars: BTreeMap<String, String>) -> Self {
        Self {
            vars,
            found: RefCell::default(),
        }
    }
}

impl Env {
    pub fn vars(&self) -> &BTreeMap<String, String> {
        &self.vars
    }

    pub fn into_vars(self) -> BTreeMap<String, String> {
        self.vars
    }

    pub fn set(&mut self, name: String, value: String) {
        if name == "PATH" {
            self.found.get_mut().clear();
        }
        self.vars.insert(name, value);
    }

    /// The same as [`find_program`], but looks where the program was the last
    /// time first. As in other shells, a new one in an earlier directory is not
    /// seen then.
    pub fn find(&self, name: &str) -> Option<PathBuf> {
        let mut found = self.found.borrow_mut();
        if let Some(file) = found.get(name).filter(|file| runs(file)) {
            return Some(file.clone());
        }
        let file = find_program(name, self.vars.get("PATH").map(String::as_str))?;
        found.insert(name.to_owned(), file.clone());
        Some(file)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn remembers_where_programs_are() {
        let dir = std::env::temp_dir().join(format!("rsh-programs-{}", std::process::id()));
        let (first, second) = (dir.join("first"), dir.join("second"));
        let path = std::env::join_paths([&first, &second]).expect("a path");
        let path = path.into_string().expect("text");
        let add = |dir: &Path| {
            std::fs::create_dir_all(dir).expect("a directory");
            // A script needs no permissions.
            std::fs::write(dir.join("tool.rsh"), "").expect("a file");
        };
        let mut env = Env::default();
        env.set("PATH".to_owned(), path.clone());
        assert_eq!(env.find("tool"), None);
        add(&second);
        assert_eq!(env.find("tool"), Some(second.join("tool.rsh")));
        add(&first);
        assert_eq!(env.find("tool"), Some(second.join("tool.rsh")));

        env.set("PATH".to_owned(), path);
        assert_eq!(env.find("tool"), Some(first.join("tool.rsh")));
        std::fs::remove_dir_all(&first).expect("removed");
        assert_eq!(env.find("tool"), Some(second.join("tool.rsh")));
        std::fs::remove_dir_all(&dir).expect("removed");
        assert_eq!(env.find("tool"), None);
    }
}
