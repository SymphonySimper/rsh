//! Starts other programs.

#![expect(
    clippy::disallowed_methods,
    reason = "this starts the programs that a script names"
)]

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};

use crate::ast::Redirect;
use crate::bytecode::{CommandPlan, PlanPart, PlanWord, StagePlan};
use crate::glob;
use crate::value::Value;

/// A message and an exit status.
pub type Failed = (String, i32);

/// One program of a command, ready to start.
#[derive(Clone, Debug)]
pub struct Step {
    /// Not a command of the shell, even if it has one with this name.
    pub external: bool,
    pub program: String,
    pub args: Vec<String>,
    pub redirects: Vec<(Redirect, String)>,
}

/// Runs commands in place of the usual way. The interactive shell needs this
/// for its own commands, and to give programs the terminal.
pub trait Host {
    /// Returns the output if `capture` is set, and else shows it.
    fn run(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
        capture: bool,
    ) -> Result<String, Failed>;

    /// Turns off a command of the shell.
    fn disable(&mut self, name: &str) -> Result<(), String>;
}

/// Fills in the arguments of a command.
pub fn resolve(plan: &CommandPlan, args: &[Value]) -> Result<Vec<Step>, Failed> {
    plan.stages
        .iter()
        .map(|stage| prepare(stage, args))
        .collect()
}

/// Runs programs joined by pipes. Fails if any of them does.
///
/// Without `keyboard`, they find no input instead of the terminal.
pub fn run(
    steps: &[Step],
    capture: bool,
    env: &BTreeMap<String, String>,
    keyboard: bool,
) -> Result<String, Failed> {
    let mut children: Vec<(String, Child)> = Vec::with_capacity(steps.len());
    let result = start(steps, capture, env, keyboard, &mut children);

    // Wait for whatever started, even if a later program did not.
    let mut failed = None;
    let last = children.len().saturating_sub(1);
    let complete = children.len() == steps.len();
    for (i, (name, child)) in children.iter_mut().enumerate() {
        match child.wait() {
            Ok(status) => {
                // `yes | head` stops `yes` early, which is not a failure.
                let early = !(complete && i == last) && stopped_by_pipe(status);
                if !status.success() && !early {
                    failed = Some(describe(name, status));
                }
            }
            Err(e) => failed = Some((format!("cannot wait for `{name}`: {e}"), 1)),
        }
    }
    let mut text = result?;
    if let Some(failed) = failed {
        return Err(failed);
    }
    text.truncate(text.trim_end_matches(['\n', '\r']).len());
    Ok(text)
}

fn start(
    steps: &[Step],
    capture: bool,
    env: &BTreeMap<String, String>,
    keyboard: bool,
    children: &mut Vec<(String, Child)>,
) -> Result<String, Failed> {
    let mut input = None;
    for (i, step) in steps.iter().enumerate() {
        let mut command = step.command(env)?;
        let reads = |(kind, _): &(Redirect, String)| kind.is_input();
        if i == 0 && !keyboard && !step.redirects.iter().any(reads) {
            command.stdin(Stdio::null());
        }
        if let Some(output) = input.take()
            && !step.redirects.iter().any(|(kind, _)| kind.is_input())
        {
            command.stdin(Stdio::from(output));
        }
        let to_file = step.redirects.iter().any(|(kind, _)| !kind.is_input());
        if (i + 1 < steps.len() || capture) && !to_file {
            command.stdout(Stdio::piped());
        }
        let mut child = command.spawn().map_err(|e| step.cannot_start(&e))?;
        input = child.stdout.take();
        children.push((step.program.clone(), child));
    }
    let mut text = Vec::new();
    if let Some(mut output) = input {
        output
            .read_to_end(&mut text)
            .map_err(|e| (format!("cannot read output: {e}"), 1))?;
    }
    String::from_utf8(text).map_err(|_| ("the output is not valid text".to_owned(), 1))
}

impl Step {
    /// The command with its files opened, but no pipes yet.
    pub fn command(&self, env: &BTreeMap<String, String>) -> Result<Command, Failed> {
        let mut command = Command::new(&self.program);
        command.args(&self.args).envs(env);
        for (kind, path) in &self.redirects {
            let file = open(*kind, path)?;
            if kind.is_input() {
                command.stdin(file);
            } else {
                command.stdout(file);
            }
        }
        Ok(command)
    }

    pub fn cannot_start(&self, error: &std::io::Error) -> Failed {
        let name = &self.program;
        if error.kind() == ErrorKind::NotFound {
            (format!("program `{name}` not found"), 127)
        } else {
            (format!("cannot run `{name}`: {}", reason(error)), 126)
        }
    }
}

/// Opens the file of a redirect, or the text of `<<<`.
pub fn open(kind: Redirect, path: &str) -> Result<File, Failed> {
    let opened = match kind {
        Redirect::Text => return feed(path).map_err(|e| (format!("cannot pass text: {e}"), 1)),
        Redirect::Read => File::open(path),
        Redirect::Write => File::create(path),
        Redirect::Append => OpenOptions::new().append(true).create(true).open(path),
    };
    opened.map_err(|e| (format!("cannot open `{path}`: {}", reason(&e)), 1))
}

/// A pipe with text in it, which ends with a new line as from any program.
fn feed(text: &str) -> std::io::Result<File> {
    /// Fits in the pipe of every system, so nobody has to read it first.
    const SMALL: usize = 4096;
    let (reader, mut writer) = std::io::pipe()?;
    let mut text = text.to_owned();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let small = text.len() <= SMALL;
    // A program that stops reading early is fine.
    let mut write = move || drop(writer.write_all(text.as_bytes()));
    if small {
        write();
    } else {
        std::thread::Builder::new().spawn(write)?;
    }
    #[cfg(unix)]
    let file = File::from(std::os::fd::OwnedFd::from(reader));
    #[cfg(windows)]
    let file = File::from(std::os::windows::io::OwnedHandle::from(reader));
    Ok(file)
}

fn prepare(stage: &StagePlan, args: &[Value]) -> Result<Step, Failed> {
    let mut words = Vec::with_capacity(stage.words.len());
    for word in &stage.words {
        if let [PlanPart::Splice(arg)] = word.parts.as_slice() {
            if let Value::List(items) = &args[*arg as usize] {
                words.extend(items.iter().map(text));
            }
        } else if word.glob {
            let pattern = build(word, args)?;
            let found = glob::find(&pattern)
                .map_err(|e| (format!("cannot search `{pattern}`: {}", reason(&e)), 1))?;
            if found.is_empty() {
                return Err((format!("no files match `{pattern}`"), 1));
            }
            words.extend(found);
        } else {
            words.push(build(word, args)?);
        }
    }
    let mut words = words.into_iter();
    let program = words
        .next()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ("there is no program to run".to_owned(), 127))?;
    let redirects = stage.redirects.iter();
    let redirects = redirects.map(|(kind, word)| Ok((*kind, build(word, args)?)));
    Ok(Step {
        external: stage.external,
        program,
        args: words.collect(),
        redirects: redirects.collect::<Result<_, Failed>>()?,
    })
}

fn build(word: &PlanWord, args: &[Value]) -> Result<String, Failed> {
    let mut out = String::new();
    for part in &word.parts {
        match part {
            PlanPart::Text(text) => out.push_str(text),
            PlanPart::Arg(arg) | PlanPart::Splice(arg) => out.push_str(&text(&args[*arg as usize])),
            PlanPart::Home => {
                let home = std::env::home_dir().ok_or(("there is no home directory".into(), 1))?;
                out.push_str(&home.to_string_lossy());
            }
        }
    }
    Ok(out)
}

fn text(value: &Value) -> String {
    let mut out = String::new();
    // Arguments are never structs or enums, so there are no names to look up.
    value.show(&[], &mut out);
    out
}

/// Opens a file, a directory or an address with the program that the system has
/// for it. Does not wait, as that program may stay open.
pub fn open_target(target: &str) -> Result<(), Failed> {
    let program = if cfg!(windows) {
        // `start` is a part of `cmd`, which gives `&` and `%` a meaning.
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let failed = |e| (format!("cannot open `{target}`: {}", reason(&e)), 1);
    let target = if is_address(target) {
        target.into()
    } else {
        // Those programs often say nothing about a file that is missing.
        std::fs::metadata(target).map_err(failed)?;
        // It also cannot be taken for an option then.
        std::path::absolute(target)
            .map_err(failed)?
            .into_os_string()
    };
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        command.arg(target);
        // Ctrl+C is not meant for it.
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
    }
    #[cfg(windows)]
    {
        // Without quotes, Explorer ends the target at a comma.
        let target = target.to_string_lossy().replace('"', "%22");
        std::os::windows::process::CommandExt::raw_arg(&mut command, format!("\"{target}\""));
    }
    let mut child = command.spawn().map_err(|e| match e.kind() {
        ErrorKind::NotFound => (format!("program `{program}` not found"), 127),
        _ => (format!("cannot run `{program}`: {}", reason(&e)), 126),
    })?;
    // Someone has to take note of its end, or the system keeps it in its list.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Whether this is something like `https://example.com`, and not a file.
fn is_address(target: &str) -> bool {
    let scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    target.starts_with("mailto:")
        || target
            .split_once("://")
            .is_some_and(|(name, _)| !name.is_empty() && name.chars().all(scheme))
}

/// An I/O error without the `(os error 2)` at the end.
pub fn reason(error: &std::io::Error) -> String {
    let text = error.to_string();
    let end = text.find(" (os error").unwrap_or(text.len());
    // Windows ends its messages with a full stop.
    let mut text = text[..end].trim_end_matches('.').to_owned();
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_lowercase();
    }
    text
}

fn describe(name: &str, status: ExitStatus) -> Failed {
    match status.code() {
        Some(code) => (format!("`{name}` failed with status {code}"), code),
        None => {
            let signal = signal(status).unwrap_or(0);
            (
                format!("`{name}` was stopped by signal {signal}"),
                128 + signal,
            )
        }
    }
}

#[cfg(unix)]
fn signal(status: ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(&status)
}

#[cfg(not(unix))]
fn signal(_: ExitStatus) -> Option<i32> {
    None
}

fn stopped_by_pipe(status: ExitStatus) -> bool {
    const SIGPIPE: i32 = 13;
    signal(status) == Some(SIGPIPE)
}

/// Finds a program the way running it would, without starting it.
pub fn find_program(name: &str, path: Option<&str>) -> Option<PathBuf> {
    if name.contains(std::path::is_separator) {
        return is_program(Path::new(name)).then(|| name.into());
    }
    let path = match path {
        Some(path) => path.into(),
        None => std::env::var_os("PATH")?,
    };
    std::env::split_paths(&path).find_map(|dir| {
        let file = dir.join(name);
        if cfg!(windows) && file.extension().is_none() {
            let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE".to_owned());
            return extensions
                .split(';')
                .map(|ext| dir.join(format!("{name}{ext}")))
                .find(|file| is_program(file));
        }
        is_program(&file).then_some(file)
    })
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    path.is_file()
}
