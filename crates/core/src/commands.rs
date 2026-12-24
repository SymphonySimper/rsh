//! Starts other programs.

#![expect(
    clippy::disallowed_methods,
    reason = "this starts the programs that a script names"
)]

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};

use crate::ast::Redirect;
use crate::bytecode::{CommandPlan, PlanPart, PlanWord, StagePlan};
use crate::exit::Exit;
use crate::glob;
use crate::value::Value;

/// A message and an exit status.
pub type Failed = (String, i32);

/// One program of a command, ready to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// Not a command of the shell, even if it has one with this name.
    pub external: bool,
    pub program: String,
    pub args: Vec<String>,
    pub redirects: Vec<(Redirect, String)>,
    /// Variables for this program only.
    pub env: Vec<(String, String)>,
    /// Where it runs, if that is not where the script does.
    pub dir: Option<String>,
}

/// Runs commands in place of the usual way. The interactive shell needs this
/// for its own commands, and to give programs the terminal.
pub trait Host {
    /// Runs a line of commands.
    fn line(&mut self, steps: &[Step], env: &BTreeMap<String, String>) -> Result<(), Failed>;

    /// Runs programs that show their output. Fails if one cannot start.
    fn status(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
    ) -> Result<Option<Exit>, Failed>;

    /// Asks the user for one line. `None` if they give none, or press Ctrl+C,
    /// which also sets the interrupt.
    fn ask(&mut self, question: &str) -> Result<Option<String>, Failed>;

    /// Lets the user choose one of these, in the same way.
    fn choose(&mut self, question: &str, items: Vec<String>) -> Result<Option<String>, Failed>;

    /// Turns off a command of the shell.
    fn disable(&mut self, name: &str) -> Result<(), String>;
}

/// What programs wrote, and how they ended.
pub struct Output {
    pub exit: Option<Exit>,
    pub stdout: String,
    pub stderr: String,
}

/// Fills in the arguments of a command.
pub fn resolve(plan: &CommandPlan, args: &[Value]) -> Result<Vec<Step>, Failed> {
    plan.stages
        .iter()
        .map(|stage| prepare(stage, args))
        .collect()
}

/// Runs programs joined by pipes, which show their output.
///
/// Without `keyboard`, they find no input instead of the terminal.
pub fn status(
    steps: &[Step],
    env: &BTreeMap<String, String>,
    keyboard: bool,
) -> Result<Option<Exit>, Failed> {
    let mut children = Vec::with_capacity(steps.len());
    let mut input = None;
    let started = steps.iter().enumerate().try_for_each(|(i, step)| {
        let mut command = step.command(env)?;
        if i == 0 && !keyboard && !step.has_input() {
            command.stdin(Stdio::null());
        }
        let last = i + 1 == steps.len();
        input = step.spawn(command, input.take(), last, &mut children)?;
        Ok(())
    });
    let exit = wait(children)?;
    started.map(|()| exit)
}

/// Runs programs joined by pipes, and returns what they wrote. As in Rust,
/// they do not read from the terminal.
pub fn output(steps: &[Step], env: &BTreeMap<String, String>) -> Result<Output, Failed> {
    let unread = |e: Error| (format!("cannot read output: {e}"), 1);
    if let [step] = steps {
        let mut command = step.command(env)?;
        if !step.has_input() {
            command.stdin(Stdio::null());
        }
        if !step.to_file() {
            command.stdout(Stdio::piped());
        }
        command.stderr(Stdio::piped());
        let child = command.spawn().map_err(|e| step.cannot_start(&e))?;
        let output = child.wait_with_output().map_err(unread)?;
        return Ok(Output {
            exit: Exit::of(&step.program, output.status),
            stdout: text(output.stdout)?,
            stderr: lossy(output.stderr),
        });
    }

    let (mut errors, writer) = std::io::pipe().map_err(unread)?;
    // Nobody may wait for room in one pipe while this reads the other.
    let errors = std::thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        errors.read_to_end(&mut bytes).map(|_| bytes)
    });
    let errors = errors.map_err(unread)?;
    let mut children = Vec::with_capacity(steps.len());
    let mut input = None;
    let started = steps.iter().enumerate().try_for_each(|(i, step)| {
        let mut command = step.command(env)?;
        if i == 0 && !step.has_input() {
            command.stdin(Stdio::null());
        }
        command.stderr(writer.try_clone().map_err(unread)?);
        input = step.spawn(command, input.take(), false, &mut children)?;
        Ok(())
    });
    drop(writer);
    let mut bytes = Vec::new();
    let read = match input.filter(|_| started.is_ok()) {
        Some(mut output) => output.read_to_end(&mut bytes).map(drop),
        None => Ok(()),
    };
    let exit = wait(children)?;
    started?;
    read.map_err(unread)?;
    let errors = errors.join().unwrap_or_else(|_| Ok(Vec::new()));
    Ok(Output {
        exit,
        stdout: text(bytes)?,
        stderr: lossy(errors.map_err(unread)?),
    })
}

fn text(bytes: Vec<u8>) -> Result<String, Failed> {
    String::from_utf8(bytes).map_err(|_| ("the output is not valid text".to_owned(), 1))
}

/// Messages are for people, so whatever can be read of them is enough.
fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Waits for programs, also if one after them did not start. Returns the last
/// that failed.
fn wait(children: Vec<(&str, Child)>) -> Result<Option<Exit>, Failed> {
    let last = children.len().saturating_sub(1);
    let mut failed = None;
    let mut lost = Ok(());
    for (i, (name, mut child)) in children.into_iter().enumerate() {
        match child.wait() {
            Ok(status) => {
                let exit = Exit::of(name, status).filter(|exit| i == last || !exit.by_pipe());
                failed = exit.or(failed);
            }
            Err(e) => lost = Err((format!("cannot wait for `{name}`: {e}"), 1)),
        }
    }
    lost.map(|()| failed)
}

impl Step {
    /// The command with its files opened, but no pipes yet.
    pub fn command(&self, env: &BTreeMap<String, String>) -> Result<Command, Failed> {
        let mut command = Command::new(&self.program);
        if cfg!(windows) {
            // It is `npm.cmd` in fact, which Windows does not look for.
            let own = self.env.iter().rfind(|(name, _)| name == "PATH");
            let path = own.map(|(_, path)| path).or_else(|| env.get("PATH"));
            if let Some(found) = find_program(&self.program, path.map(String::as_str)) {
                command = Command::new(found);
            }
        }
        command.args(&self.args).envs(env);
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        if let Some(dir) = &self.dir {
            command.current_dir(dir);
        }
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

    pub fn has_input(&self) -> bool {
        self.redirects.iter().any(|(kind, _)| kind.is_input())
    }

    /// Whether its output goes to a file.
    pub fn to_file(&self) -> bool {
        self.redirects.iter().any(|(kind, _)| !kind.is_input())
    }

    /// Replaces what it reads, or where it writes.
    pub fn redirect(&mut self, new: (Redirect, String)) {
        let input = new.0.is_input();
        self.redirects.retain(|(kind, _)| kind.is_input() != input);
        self.redirects.push(new);
    }

    /// Starts it, reading `input`. Returns its output, unless that is shown.
    fn spawn<'a>(
        &'a self,
        mut command: Command,
        input: Option<ChildStdout>,
        shown: bool,
        children: &mut Vec<(&'a str, Child)>,
    ) -> Result<Option<ChildStdout>, Failed> {
        if let Some(input) = input.filter(|_| !self.has_input()) {
            command.stdin(input);
        }
        if !shown && !self.to_file() {
            command.stdout(Stdio::piped());
        }
        let mut child = command.spawn().map_err(|e| self.cannot_start(&e))?;
        let output = child.stdout.take();
        children.push((&self.program, child));
        Ok(output)
    }

    pub fn cannot_start(&self, error: &Error) -> Failed {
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

/// A pipe with text in it.
fn feed(text: &str) -> std::io::Result<File> {
    /// Fits in the pipe of every system, so nobody has to read it first.
    const SMALL: usize = 4096;
    let (reader, mut writer) = std::io::pipe()?;
    let text = text.to_owned();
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
                words.extend(items.iter().map(shown));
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
    let redirects = redirects.map(|(kind, word)| {
        let mut target = build(word, args)?;
        // At the prompt, text is like the output of a program.
        if *kind == Redirect::Text && !target.ends_with('\n') {
            target.push('\n');
        }
        Ok((*kind, target))
    });
    Ok(Step {
        external: stage.external,
        program,
        args: words.collect(),
        redirects: redirects.collect::<Result<_, Failed>>()?,
        env: Vec::new(),
        dir: None,
    })
}

fn build(word: &PlanWord, args: &[Value]) -> Result<String, Failed> {
    let mut out = String::new();
    for part in &word.parts {
        match part {
            PlanPart::Text(text) => out.push_str(text),
            PlanPart::Arg(arg) | PlanPart::Splice(arg) => {
                out.push_str(&shown(&args[*arg as usize]))
            }
            PlanPart::Home => {
                let home = std::env::home_dir().ok_or(("there is no home directory".into(), 1))?;
                out.push_str(&home.to_string_lossy());
            }
        }
    }
    Ok(out)
}

fn shown(value: &Value) -> String {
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
pub fn reason(error: &Error) -> String {
    let text = error.to_string();
    let end = text.find(" (os error").unwrap_or(text.len());
    // Windows ends its messages with a full stop.
    let mut text = text[..end].trim_end_matches('.').to_owned();
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_lowercase();
    }
    text
}

/// The signal that stopped a program.
#[cfg(unix)]
pub fn signal(status: ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(&status)
}

/// Windows has none, but a status for Ctrl+C.
#[cfg(not(unix))]
pub fn signal(status: ExitStatus) -> Option<i32> {
    const CONTROL_C: i32 = 0xC000_013A_u32 as i32;
    const SIGINT: i32 = 2;
    (status.code() == Some(CONTROL_C)).then_some(SIGINT)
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn finds_batch_files() {
        let dir = std::env::temp_dir().join(format!("rsh-batch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        std::fs::write(dir.join("greet.cmd"), "@echo hello %1\r\n").expect("a file");
        let step = Step {
            external: true,
            program: "greet".to_owned(),
            args: vec!["you".to_owned()],
            redirects: Vec::new(),
            env: Vec::new(),
            dir: None,
        };
        let path = dir.display().to_string();
        let output = output(&[step], &BTreeMap::from([("PATH".to_owned(), path)]));
        std::fs::remove_dir_all(&dir).expect("removed");
        assert_eq!(output.expect("it starts").stdout.trim(), "hello you");
    }
}
