//! Small text files that several shells may change at the same time.
//!
//! Each has a lock file beside it, which the system lets go of even if a shell
//! crashes. Reading needs no lock, as a file is only ever replaced as a whole
//! or made longer.

#![expect(
    clippy::disallowed_methods,
    reason = "called in threads, or by commands that the user ran"
)]

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::Path;

/// Replaces the text of a file, unless `change` returns `None`.
pub fn change(file: &Path, change: impl FnOnce(&str) -> Option<String>) -> io::Result<()> {
    let _lock = lock(file)?;
    let Some(text) = change(&read(file)?) else {
        return Ok(());
    };
    // Write beside it and rename, so that nobody reads half a file.
    let new = file.with_extension("tmp");
    let mut out = private().write(true).truncate(true).open(&new)?;
    out.write_all(text.as_bytes())?;
    drop(out);
    fs::rename(&new, file)
}

pub fn append(file: &Path, text: &str) -> io::Result<()> {
    let _lock = lock(file)?;
    private()
        .append(true)
        .open(file)?
        .write_all(text.as_bytes())
}

/// The text of a file, or nothing if there is none yet.
pub fn read(file: &Path) -> io::Result<String> {
    match fs::read(file) {
        Ok(bytes) => Ok(String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Waits for other shells, until the result is dropped.
fn lock(file: &Path) -> io::Result<File> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let lock = private().write(true).open(file.with_extension("lock"))?;
    match lock.lock() {
        // Some network drives cannot do this. Saving still matters more.
        Err(e) if e.kind() != ErrorKind::Unsupported => Err(e),
        _ => Ok(lock),
    }
}

/// Creates files that only the user can read.
fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loses_nothing_when_shells_write_together() {
        let dir = std::env::temp_dir().join(format!("rsh-store-{}", std::process::id()));
        let file = dir.join("list.txt");
        std::thread::scope(|scope| {
            for shell in 0..8 {
                let file = &file;
                scope.spawn(move || {
                    for i in 0..25 {
                        let line = format!("{shell} {i}\n");
                        if i % 2 == 0 {
                            append(file, &line).expect("append");
                        } else {
                            change(file, |text| Some(text.to_owned() + &line)).expect("change");
                        }
                    }
                });
            }
        });
        let text = read(&file).expect("text");
        #[cfg(unix)]
        {
            let mode = std::os::unix::fs::MetadataExt::mode(&file.metadata().expect("file"));
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_dir_all(&dir).expect("remove");
        assert_eq!(text.lines().count(), 200);
    }
}
