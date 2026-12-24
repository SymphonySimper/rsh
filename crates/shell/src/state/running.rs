//! Running the steps of a line: programs, and commands of the shell.

use std::collections::BTreeMap;
use std::io;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;

use rsh_core::{Exit, Failed, Step, find_program};

use crate::commands::COMMANDS;
use crate::files::{Args, Io};
use crate::{files, finder};

use super::{Helper, Input, Output, State, choose, no_keyboard};

impl State {
    pub(super) fn part(
        &self,
        step: &Step,
        alone: bool,
        first: bool,
        env: &BTreeMap<String, String>,
    ) -> Result<Part, Failed> {
        if step.external {
            return program(step, resolve(&step.program, env)?, env);
        }
        let name = step.program.as_str();
        let from_file = step.redirects.iter().any(|(kind, _)| kind.is_input());
        let has_input = !first || from_file;
        if let Some(text) = self.text(name, &step.args, env) {
            return text.map(Part::Text);
        }
        if name == "pick" {
            if !self.attended {
                return no_keyboard(name);
            }
            return Ok(Part::Pick(step.args.join(" ")));
        }
        if COMMANDS.iter().any(|(own, ..)| *own == name) {
            let why = if alone {
                "cannot be redirected"
            } else {
                "does not work in a pipe"
            };
            return Err((format!("`{name}` {why}"), 2));
        }
        let unknown = match files::parse(name, &step.args) {
            Some(Ok(_)) if files::may_block(name, &step.args, has_input) => {
                Some(("which file? Give at least one path".to_owned(), 2))
            }
            Some(Ok(_)) => return Ok(Part::Files(step.program.clone(), step.args.clone())),
            // Perhaps the program of the same name knows the option.
            Some(Err(message)) => Some((message, 2)),
            None => None,
        };
        let path = resolve(name, env).map_err(|missing| unknown.unwrap_or(missing))?;
        program(step, path, env)
    }

    /// Gives the terminal to programs until they have ended.
    #[cfg(unix)]
    pub(super) fn start(
        &mut self,
        commands: Vec<Command>,
        helpers: Vec<Helper>,
    ) -> Result<Option<Exit>, Failed> {
        let names = commands.iter().map(name_of).collect::<Vec<_>>();
        let job = crate::foreground::Job::start(commands).map_err(|(i, e)| {
            let why = rsh_core::reason(&e);
            (format!("cannot run `{}`: {why}", names[i]), 126)
        })?;
        let failed = job.wait();
        let failed = failed.map_err(|e| (format!("lost `{}`: {e}", names[0]), 1))?;
        let helped = finish(helpers);
        if failed.is_none() {
            helped?;
        }
        Ok(failed)
    }
}

fn name_of(command: &Command) -> String {
    command.get_program().to_string_lossy().into_owned()
}

/// `path` is where the program was found.
fn program(step: &Step, path: PathBuf, env: &BTreeMap<String, String>) -> Result<Part, Failed> {
    let mut step = step.clone();
    if cfg!(windows) {
        // Finds `npm.cmd` for `npm`, which Windows itself does not.
        step.program = path.display().to_string();
    }
    step.command(env).map(Part::Program)
}

/// One part of a pipe.
pub(super) enum Part {
    Text(String),
    /// Choose from the input, starting with these words.
    Pick(String),
    Files(String, Vec<String>),
    Program(Command),
}

/// Runs programs without giving them the terminal.
pub(super) fn run_plain(
    commands: Vec<Command>,
    helpers: Vec<Helper>,
) -> Result<Option<Exit>, Failed> {
    let mut children = Vec::new();
    let mut started = Ok(());
    for mut command in commands {
        let name = name_of(&command);
        match command.spawn() {
            Ok(child) => children.push((name, child)),
            Err(e) => {
                let message = format!("cannot run `{name}`: {}", rsh_core::reason(&e));
                started = Err((message, 126));
                break;
            }
        }
    }
    let mut failed = None;
    for (name, mut child) in children {
        let status = child.wait();
        let status = status.map_err(|e| (format!("lost `{name}`: {e}"), 1))?;
        let exit = Exit::of(&name, status).filter(|exit| !exit.by_pipe());
        failed = failed.or(exit);
    }
    let helped = finish(helpers);
    started?;
    if failed.is_none() {
        helped?;
    }
    Ok(failed)
}

/// Runs one of the shell's own commands.
pub(super) fn help_with(
    part: Part,
    input: Input,
    out: Output,
    interrupt: &AtomicBool,
) -> Result<(), Failed> {
    let terminal = out.is_none() && io::IsTerminal::is_terminal(&io::stdout());
    let out = out.unwrap_or_else(|| Box::new(io::stdout()));
    let mut io = Io {
        input,
        out: Box::new(io::BufWriter::with_capacity(1 << 16, out)),
        terminal,
        interrupt,
    };
    match part {
        Part::Pick(words) => {
            let (title, items) = match io.input.take() {
                Some(input) => ("Pick", finder::lines(input)),
                None => ("Files", finder::files(false)),
            };
            match choose(title, items, &words)? {
                Some(line) => {
                    let written = writeln!(io.out, "{line}").and_then(|()| io.out.flush());
                    written.map_err(files::output)
                }
                None => Err((String::new(), 130)),
            }
        }
        // A program after it that stops reading early is fine.
        Part::Text(text) => {
            let written = io
                .out
                .write_all(text.as_bytes())
                .and_then(|()| io.out.flush());
            match written {
                Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(files::output(e)),
                _ => Ok(()),
            }
        }
        Part::Files(name, args) => {
            let args: Args = match files::parse(&name, &args) {
                Some(Ok(args)) => args,
                Some(Err(message)) => return Err((message, 2)),
                None => return Err((format!("`{name}` is not a command"), 127)),
            };
            files::run(&name, &args, &mut io)
        }
        Part::Program(_) => Ok(()),
    }
}

pub(super) fn finish(helpers: Vec<Helper>) -> Result<(), Failed> {
    let mut result = Ok(());
    for helper in helpers {
        let stopped = Err(("a command stopped unexpectedly".to_owned(), 1));
        result = result.and(helper.join().unwrap_or(stopped));
    }
    result
}

pub(super) fn resolve(name: &str, env: &BTreeMap<String, String>) -> Result<PathBuf, Failed> {
    let path = env.get("PATH").map(String::as_str);
    find_program(name, path).ok_or_else(|| {
        // Many expect it, but only some systems have a program for it.
        let hint = match name {
            "echo" => ": use `print(...)`, or `program <<< {text}`",
            _ => "",
        };
        (format!("program `{name}` not found{hint}"), 127)
    })
}
