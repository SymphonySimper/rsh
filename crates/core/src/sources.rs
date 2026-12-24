//! The files of a script: the one that is started, and those of its modules.
//!
//! They become one text, in which `mod web;` is `mod web { ... }` with what is
//! in the file. This remembers where each part came from, for messages.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use crate::ast::{Name, Script};
use crate::diag::Diag;
use crate::parser::parse;

/// The file of a module that has a directory. `run.rsh` is only for `run`.
const MAIN: &str = "main.rsh";

/// A file, or lines that somebody typed.
struct File {
    /// What messages call it: its path, if it has one.
    name: String,
    text: String,
}

/// From `start` on, the text is that of a file from `at` on.
struct Part {
    start: usize,
    file: usize,
    at: usize,
}

pub struct Sources<'a> {
    text: Cow<'a, str>,
    name: &'a str,
    files: Vec<File>,
    /// None if there is only one file.
    parts: Vec<Part>,
}

/// Whether some of its modules are in other files.
pub fn has_files(script: &Script) -> bool {
    let mut mods = script.mods.iter();
    mods.any(|def| def.script.as_ref().is_none_or(has_files))
}

impl<'a> Sources<'a> {
    /// Text that has no modules in other files.
    pub fn single(name: &'a str, text: &'a str) -> Self {
        Self {
            text: Cow::Borrowed(text),
            name,
            files: Vec::new(),
            parts: Vec::new(),
        }
    }

    /// Reads the files of all modules. Fails with a message for the user.
    pub fn read(name: &'a str, text: &'a str) -> Result<Self, String> {
        let mut sources = Self::single(name, text);
        // Mistakes in it are found later, with all others.
        if !parse(text).is_ok_and(|script| has_files(&script)) {
            return Ok(sources);
        }
        sources.text = Cow::Owned(String::new());
        // A script is often linked into a directory of `PATH`, without them.
        let file = real_place(Path::new(name));
        let dir = file.parent().unwrap_or(Path::new(""));
        sources.add(name.to_owned(), text.to_owned(), dir)?;
        Ok(sources)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Adds a file. Its modules are in `dir`.
    fn add(&mut self, name: String, text: String, dir: &Path) -> Result<(), String> {
        let script = parse(&text).map_err(|diag| diag.render(&name, &text))?;
        let mut outside = Vec::new();
        find_files(&script, dir, &mut outside);
        let file = self.files.len();
        self.files.push(File {
            name: name.clone(),
            text: text.clone(),
        });
        // A line such as `#!/usr/bin/env rsh-run` can only be at the start.
        let mut at = match text.starts_with("#!") && file > 0 {
            true => text.find('\n').unwrap_or(text.len()),
            false => 0,
        };
        for (module, end, dir) in outside {
            // Up to the `;`.
            self.copy(file, at, &text[at..end - 1]);
            let path = file_of(module, &dir).map_err(|diag| diag.render(&name, &text))?;
            let inner = read_file(&path).map_err(|e| {
                let message = format!("cannot read `{}`: {}", path.display(), crate::reason(&e));
                Diag::new(module.span, message).render(&name, &text)
            })?;
            self.text.to_mut().push_str(" {");
            self.add(path.display().to_string(), inner, &dir.join(module.text))?;
            self.text.to_mut().push_str("\n}");
            at = end;
        }
        self.copy(file, at, &text[at..]);
        Ok(())
    }

    fn copy(&mut self, file: usize, at: usize, text: &str) {
        let start = self.text.len();
        self.parts.push(Part { start, file, at });
        self.text.to_mut().push_str(text);
    }

    fn part(&self, position: u32) -> Option<&Part> {
        let position = position as usize;
        let after = self.parts.partition_point(|part| part.start <= position);
        self.parts.get(after.checked_sub(1)?)
    }

    /// The file that something in the text is from.
    pub fn file_at(&self, position: u32) -> &Path {
        let part = self.part(position);
        Path::new(part.map_or(self.name, |part| &self.files[part.file].name))
    }

    /// A message with the line that it is about.
    pub fn render(&self, diag: &Diag) -> String {
        let Some(part) = self.part(diag.span.start) else {
            return diag.render(self.name, &self.text);
        };
        let file = &self.files[part.file];
        let mut diag = diag.clone();
        let local = |position: u32| (position as usize + part.at - part.start) as u32;
        diag.span.end = local(diag.span.end);
        diag.span.start = local(diag.span.start);
        diag.render(&file.name, &file.text)
    }
}

/// The modules in other files: where each is named, where that ends, and the
/// directory to look in.
fn find_files<'s>(script: &Script<'s>, dir: &Path, found: &mut Vec<(Name<'s>, usize, PathBuf)>) {
    for def in &script.mods {
        match &def.script {
            Some(script) => find_files(script, &dir.join(def.name.text), found),
            None => found.push((def.name, def.span.end as usize, dir.to_owned())),
        }
    }
}

/// `web.rsh`, or `web/main.rsh` for one with a directory.
#[expect(
    clippy::disallowed_methods,
    reason = "these files are part of a script that the user started, or completion asks from a thread"
)]
fn file_of(module: Name, dir: &Path) -> Result<PathBuf, Diag> {
    let name = module.text;
    let paths = [dir.join(format!("{name}.rsh")), dir.join(name).join(MAIN)];
    let shown = paths.each_ref().map(|path| path.display());
    match paths.each_ref().map(|path| path.is_file()) {
        [true, false] => Ok(paths[0].clone()),
        [false, true] => Ok(paths[1].clone()),
        [true, true] => {
            let message = format!(
                "`{name}` is in two files: `{}` and `{}`",
                shown[0], shown[1]
            );
            Err(Diag::new(module.span, message).help("remove one"))
        }
        [false, false] => {
            let message = format!("there is no file for the module `{name}`");
            let help = format!("it belongs in `{}` or `{}`", shown[0], shown[1]);
            Err(Diag::new(module.span, message).help(help))
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "the same as for `file_of`")]
fn real_place(file: &Path) -> Cow<'_, Path> {
    match file.is_symlink().then(|| file.canonicalize()) {
        Some(Ok(real)) => Cow::Owned(real),
        _ => Cow::Borrowed(file),
    }
}

#[expect(clippy::disallowed_methods, reason = "the same as for `file_of`")]
fn read_file(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}
