//! Changes files and directories. Scripts do this through `fs`, and the
//! shell through its commands, so both are equally careful.

#![expect(
    clippy::disallowed_methods,
    reason = "a script or a command asked for these files"
)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use crate::commands::{Failed, reason};
use crate::paths;
use crate::value::{Data, Value};

/// What to do with a directory that has something in it.
#[derive(Clone, Copy)]
pub enum Full {
    Include,
    /// Leave it alone, and say what would include it.
    Refuse(&'static str),
}

pub fn fail(what: &str, path: impl AsRef<Path>, e: &io::Error) -> Failed {
    let path = path.as_ref().display();
    (format!("cannot {what} `{path}`: {}", reason(e)), 1)
}

pub fn create_dir(path: &str) -> Result<(), Failed> {
    fs::create_dir_all(path).map_err(|e| fail("create", path, &e))
}

/// Creates a file, or marks it as changed now.
pub fn touch(path: &str) -> Result<(), Failed> {
    let file = fs::OpenOptions::new().create(true).append(true).open(path);
    let file = file.map_err(|e| fail("create", path, &e))?;
    let changed = file.set_modified(SystemTime::now());
    changed.map_err(|e| fail("change", path, &e))
}

/// Deletes links, and not what they lead to.
pub fn remove(path: &str, full: Full) -> Result<(), Failed> {
    let info = fs::symlink_metadata(path).map_err(|e| fail("delete", path, &e))?;
    if !info.is_dir() {
        return remove_file(path.as_ref(), &info).map_err(|e| fail("delete", path, &e));
    }
    if let Full::Refuse(instead) = full {
        return fs::remove_dir(path).map_err(|e| match e.kind() {
            io::ErrorKind::DirectoryNotEmpty => {
                (format!("`{path}` is not empty: use `{instead}`"), 1)
            }
            _ => fail("delete", path, &e),
        });
    }
    let whole = fs::canonicalize(path).map_err(|e| fail("delete", path, &e))?;
    let holds = |dir: Option<PathBuf>| {
        let dir = dir.and_then(|dir| dir.canonicalize().ok());
        dir.is_some_and(|dir| dir.starts_with(&whole))
    };
    if holds(std::env::home_dir()) || holds(std::env::current_dir().ok()) {
        let message = format!("`{path}` holds your home or current directory, so it stays");
        return Err((message, 1));
    }
    fs::remove_dir_all(path).map_err(|e| fail("delete", path, &e))
}

fn remove_file(path: &Path, info: &fs::Metadata) -> io::Result<()> {
    fs::remove_file(path).or_else(|e| {
        // On Windows, a link to a directory counts as one.
        if info.is_symlink() {
            fs::remove_dir(path)
        } else {
            Err(e)
        }
    })
}

pub fn copy(from: &str, to: &str, full: Full) -> Result<(), Failed> {
    let (from, to, info) = target("copy", from, to)?;
    if let (true, Full::Refuse(instead)) = (info.is_dir(), full) {
        let from = from.display();
        return Err((format!("`{from}` is a directory: use `{instead}`"), 1));
    }
    copy_all(from, &to, false)
}

pub fn rename(from: &str, to: &str) -> Result<(), Failed> {
    let (from, to, info) = target("move", from, to)?;
    match fs::rename(from, &to) {
        // Another disk, so copy it over instead.
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        other => return other.map_err(|e| fail("move", from, &e)),
    }
    copy_all(from, &to, true)?;
    let gone = if info.is_dir() {
        fs::remove_dir_all(from)
    } else {
        remove_file(from, &info)
    };
    gone.map_err(|e| fail("delete", from, &e))
}

/// Where something goes: into `to` if that is a directory. Refuses what would
/// destroy it.
fn target<'p>(
    what: &str,
    source: &'p str,
    to: &str,
) -> Result<(&'p Path, PathBuf, fs::Metadata), Failed> {
    let from = Path::new(source);
    let mut to = PathBuf::from(to);
    if to.is_dir() {
        let full = fs::canonicalize(from).map_err(|e| fail(what, source, &e))?;
        let name = from.file_name().or(full.file_name());
        to.push(name.unwrap_or_default());
    }
    let info = fs::symlink_metadata(from).map_err(|e| fail(what, source, &e))?;
    // Copying a file onto itself would empty it.
    let full = fs::canonicalize(from).ok().zip(fs::canonicalize(&to).ok());
    // `mv readme README`, where the system sees one name for both.
    let lower = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let renames_case =
        what == "move" && from.file_name() != to.file_name() && lower(from) == lower(&to);
    if full.is_some_and(|(from, to)| from == to) && !renames_case {
        return Err((format!("`{source}` and `{}` are the same", to.display()), 1));
    }
    if info.is_dir() && inside(&to, from) {
        return Err((format!("cannot {what} `{source}` into itself"), 1));
    }
    Ok((from, to, info))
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
fn copy_all(from: &Path, to: &Path, links: bool) -> Result<(), Failed> {
    let info = if links {
        fs::symlink_metadata(from)
    } else {
        fs::metadata(from)
    };
    let info = info.map_err(|e| fail("copy", from, &e))?;
    if info.is_symlink() {
        return copy_link(from, to).map_err(|e| fail("copy", from, &e));
    }
    if !info.is_dir() {
        let copied = fs::copy(from, to);
        return copied.map(drop).map_err(|e| fail("copy", from, &e));
    }
    if !to.is_dir() {
        fs::create_dir(to).map_err(|e| fail("create", to, &e))?;
    }
    for entry in fs::read_dir(from).map_err(|e| fail("read", from, &e))? {
        let entry = entry.map_err(|e| fail("read", from, &e))?;
        // Links inside a directory could lead anywhere, even back to it.
        copy_all(&entry.path(), &to.join(entry.file_name()), true)?;
    }
    Ok(())
}

#[cfg(unix)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)
}

#[cfg(windows)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    if from.is_dir() {
        std::os::windows::fs::symlink_dir(target, to)
    } else {
        std::os::windows::fs::symlink_file(target, to)
    }
}

/// Lists a directory by name. Its fields match `signatures::ENTRY_FIELDS`.
pub(crate) fn list(path: &str) -> io::Result<Vec<Value>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Follow links, but still list the broken ones.
        let info = fs::metadata(entry.path()).or_else(|_| entry.metadata())?;
        let full = if path == "." {
            name.clone()
        } else {
            // With one kind of separator on Windows, whatever was asked for.
            paths::tidy(&entry.path()).to_string_lossy().into_owned()
        };
        entries.push((name, full, info));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let entries = entries.into_iter().map(|(name, path, info)| {
        let fields = vec![
            Value::str(name),
            Value::str(path),
            Value::Int(info.len() as i64),
            Value::Bool(info.is_dir()),
        ];
        Value::Data(Rc::new(Data { shape: 0, fields }))
    });
    Ok(entries.collect())
}
