//! Starts other programs.

#![expect(
    clippy::disallowed_methods,
    reason = "this starts the programs that a script names"
)]

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, PipeReader, PipeWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::ast::Redirect;
use crate::exit::Exit;
use crate::pipes::{Pipe, Worker, wait};

/// The program that runs scripts, and what their names end with.
pub const RUNNER: &str = "rsh-run";
pub const SCRIPT: &str = "rsh";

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
    /// Whether its errors go into the pipe too.
    pub pipes_errors: bool,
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

/// Runs programs joined by pipes, which show their output.
///
/// Without `keyboard`, they find no input instead of the terminal.
pub fn status(
    steps: &[Step],
    env: &BTreeMap<String, String>,
    keyboard: bool,
) -> Result<Option<Exit>, Failed> {
    let (workers, started) = start(steps, env, keyboard, None);
    let exit = wait(workers)?;
    started.map(|_| exit)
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
    let (workers, started) = start(steps, env, false, Some(writer));
    let mut bytes = Vec::new();
    let read = match &started {
        Ok(Some(output)) => { output }.read_to_end(&mut bytes).map(drop),
        _ => Ok(()),
    };
    let exit = wait(workers)?;
    started?;
    read.map_err(unread)?;
    let errors = errors.join().unwrap_or_else(|_| Ok(Vec::new()));
    Ok(Output {
        exit,
        stdout: text(bytes)?,
        stderr: lossy(errors.map_err(unread)?),
    })
}

/// Starts programs joined by pipes. With somewhere to write `errors`, also
/// returns the output of the last. Whatever did start is there if another
/// could not.
fn start<'a>(
    steps: &'a [Step],
    env: &BTreeMap<String, String>,
    keyboard: bool,
    errors: Option<PipeWriter>,
) -> (Vec<Worker<'a>>, Result<Option<PipeReader>, Failed>) {
    let mut workers = Vec::with_capacity(steps.len());
    let mut input = None;
    let started = steps.iter().enumerate().try_for_each(|(i, step)| {
        let mut command = step.command(env)?;
        if let Some(errors) = &errors {
            let errors = errors.try_clone();
            command.stderr(errors.map_err(|e| (format!("cannot read output: {e}"), 1))?);
        }
        if let Some(input) = input.take().filter(|_| !step.has_input()) {
            command.stdin(input);
        } else if i == 0 && !keyboard && !step.has_input() {
            command.stdin(Stdio::null());
        }
        let mut kept = None;
        let last = i + 1 == steps.len();
        if (!last || errors.is_some()) && !step.to_file() {
            let pipe = Pipe::new()?;
            command.stdout(pipe.writer);
            input = Some(pipe.reader);
            kept = pipe.kept.filter(|_| !last);
        }
        let child = command.spawn().map_err(|e| step.cannot_start(&e))?;
        workers.push(Worker::Program(&step.program, child, kept));
        Ok(())
    });
    (workers, started.map(|()| input))
}

fn text(bytes: Vec<u8>) -> Result<String, Failed> {
    String::from_utf8(bytes).map_err(|_| ("the output is not valid text".to_owned(), 1))
}

/// For text where whatever can be read is enough, such as messages for people.
pub fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

impl Step {
    /// The command with its files opened, but no pipes yet.
    pub fn command(&self, env: &BTreeMap<String, String>) -> Result<Command, Failed> {
        let own = self.env.iter().rfind(|(name, _)| name == "PATH");
        let path = own.map(|(_, path)| path).or_else(|| env.get("PATH"));
        let found = find_program(&self.program, path.map(String::as_str));
        let script = found.as_ref().filter(|file| is_script(file));
        let mut command = match &found {
            _ if script.is_some() => Command::new(runner()),
            // Nobody has to look for it again. And Windows would not find
            // `npm`, which is `npm.cmd` in fact.
            Some(file) if cfg!(windows) || file.is_absolute() => Command::new(file),
            _ => Command::new(&self.program),
        };
        // Some programs do different things for different names.
        #[cfg(unix)]
        if script.is_none() {
            std::os::unix::process::CommandExt::arg0(&mut command, &self.program);
        }
        command.args(script);
        command.args(&self.args).envs(env);
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        if let Some(dir) = &self.dir {
            command.current_dir(dir);
        }
        for (kind, path) in &self.redirects {
            let file = open(*kind, path)?;
            if kind.is_input() {
                command.stdin(file);
                continue;
            }
            if kind.has_errors() {
                let file = file.try_clone();
                command.stderr(file.map_err(|e| cannot_open(path, &e))?);
            }
            if kind.has_output() {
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
        self.redirects.iter().any(|(kind, _)| kind.has_output())
    }

    /// Replaces what it reads, or where it writes.
    pub fn redirect(&mut self, new: (Redirect, String)) {
        let input = new.0.is_input();
        self.redirects.retain(|(kind, _)| kind.is_input() != input);
        self.redirects.push(new);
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

/// The file that forgets what is written to it. The name works on every system.
const NOWHERE: &str = "/dev/null";
/// What the system calls it.
const NULL: &str = if cfg!(windows) { "NUL" } else { NOWHERE };

/// Opens the file of a redirect, or the text of `<<<`.
pub fn open(kind: Redirect, path: &str) -> Result<File, Failed> {
    let input = kind.is_input();
    let opened = match kind {
        Redirect::Text => return feed(path).map_err(|e| (format!("cannot pass text: {e}"), 1)),
        // Windows cannot create this one, or make it empty.
        _ if path == NOWHERE => OpenOptions::new().read(input).write(!input).open(NULL),
        Redirect::Read => File::open(path),
        Redirect::Write(_) => File::create(path),
        Redirect::Append(_) => OpenOptions::new().append(true).create(true).open(path),
    };
    opened.map_err(|e| cannot_open(path, &e))
}

fn cannot_open(path: &str, error: &Error) -> Failed {
    (format!("cannot open `{path}`: {}", reason(error)), 1)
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

/// Whether a signal stops a program that writes to nobody.
pub const SIGNALS: bool = cfg!(unix);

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

/// Finds a program the way running it would, without starting it. If there is
/// none, this looks for a script with that name.
pub fn find_program(name: &str, path: Option<&str>) -> Option<PathBuf> {
    let runs = |file: &Path| is_program(file) || is_script(file) && file.is_file();
    if name.contains(std::path::is_separator) {
        return runs(Path::new(name)).then(|| name.into());
    }
    let path = match path {
        Some(path) => path.into(),
        None => std::env::var_os("PATH")?,
    };
    let dirs = || std::env::split_paths(&path);
    let extensions = match cfg!(windows) && Path::new(name).extension().is_none() {
        true => std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE".to_owned()),
        false => String::new(),
    };
    let mut programs = dirs().flat_map(|dir| {
        let names = extensions.split(';');
        names.map(move |extension| dir.join(format!("{name}{extension}")))
    });
    let script = || {
        let named = |dir: PathBuf| dir.join(format!("{name}.{SCRIPT}"));
        dirs().map(named).find(|file| file.is_file())
    };
    programs.find(|file| runs(file)).or_else(script)
}

/// Whether this is a script in rsh, by its name. It needs no first line that
/// says so, and the system does not have to know how to start it.
pub fn is_script(file: &Path) -> bool {
    file.extension()
        .is_some_and(|extension| extension == SCRIPT)
}

/// The program that runs scripts, which is installed next to the shell.
fn runner() -> PathBuf {
    let name = format!("{RUNNER}{}", std::env::consts::EXE_SUFFIX);
    let near = std::env::current_exe().map(|this| this.with_file_name(&name));
    let near = near.ok().filter(|file| file.is_file());
    near.unwrap_or_else(|| name.into())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Stream;

    #[test]
    fn forgets_on_every_system() {
        for kind in [Redirect::Write, Redirect::Append] {
            let file = open(kind(Stream::Both), NOWHERE);
            file.expect("a file").write_all(b"x").expect("written");
        }
        let mut text = String::new();
        let file = open(Redirect::Read, NOWHERE);
        file.expect("a file")
            .read_to_string(&mut text)
            .expect("read");
        assert_eq!(text, "");
    }

    #[cfg(windows)]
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
            pipes_errors: false,
            env: Vec::new(),
            dir: None,
        };
        let path = dir.display().to_string();
        let output = output(&[step], &BTreeMap::from([("PATH".to_owned(), path)]));
        std::fs::remove_dir_all(&dir).expect("removed");
        assert_eq!(output.expect("it starts").stdout.trim(), "hello you");
    }
}
