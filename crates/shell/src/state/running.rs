//! Running the steps of a line: programs, and commands of the shell.

use std::collections::BTreeMap;
use std::io::{self, PipeReader, Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rsh_core::{Exit, Failed, Step, Worker, find_program, wait};

use crate::commands::COMMANDS;
use crate::files::{Args, Io};
use crate::{files, items};

use super::{Helper, State, choose, no_keyboard};

impl State {
    pub(super) fn part(
        &self,
        step: &Step,
        alone: bool,
        first: bool,
        env: &BTreeMap<String, String>,
    ) -> Result<Part, Failed> {
        if step.external {
            let file = self.find(step, env)?;
            return Ok(Part::Program(file, step.command(env)?));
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
        let file = match unknown {
            Some(unknown) => resolve(name, env).map_err(|_| unknown)?,
            None => self.find(step, env)?,
        };
        Ok(Part::Program(file, step.command(env)?))
    }

    /// The program of a step. Keeps what is missing, for a hint.
    fn find(&self, step: &Step, env: &BTreeMap<String, String>) -> Result<PathBuf, Failed> {
        resolve(&step.program, env).inspect_err(|_| {
            self.missing
                .replace(Some((step.program.clone(), step.args.clone())));
        })
    }

    /// Gives the terminal to programs until they have ended.
    #[cfg(unix)]
    pub(super) fn start(&self, stages: Vec<Stage>) -> Result<Option<Exit>, Failed> {
        let mut commands = Vec::new();
        let mut helpers = Vec::new();
        for stage in stages {
            match stage {
                Stage::Program(name, command, _) => commands.push((name, command)),
                Stage::Own(part, streams) => {
                    helpers.push(Worker::Thread(in_thread(part, streams, &self.interrupt)));
                }
            }
        }
        let job = crate::foreground::Job::start(commands, &self.interrupt);
        let job = job.map_err(|(name, e)| cannot_run(name, &e))?;
        let failed = job.wait();
        let failed = failed.map_err(|e| (format!("lost a program: {e}"), 1))?;
        let helped = wait(helpers);
        match failed {
            None => helped,
            failed => Ok(failed),
        }
    }
}

/// One part of a pipe.
pub(super) enum Part {
    Text(String),
    /// Choose from the input, starting with these words.
    Pick(String),
    Files(String, Vec<String>),
    /// Where it is, and how to start it.
    Program(PathBuf, Command),
}

/// Runs programs without giving them the terminal.
pub(super) fn run_plain(
    stages: Vec<Stage>,
    interrupt: &Arc<AtomicBool>,
) -> Result<Option<Exit>, Failed> {
    let mut workers = Vec::new();
    let mut started = Ok(());
    for stage in stages {
        workers.push(match stage {
            Stage::Program(name, mut command, kept) => match command.spawn() {
                Ok(child) => Worker::Program(name, child, kept),
                Err(e) => {
                    started = Err(cannot_run(name, &e));
                    break;
                }
            },
            Stage::Own(part, streams) => Worker::Thread(in_thread(part, streams, interrupt)),
        });
    }
    let result = wait(workers);
    started?;
    result
}

fn cannot_run(name: &str, e: &io::Error) -> Failed {
    let why = rsh_core::reason(e);
    (format!("cannot run `{name}`: {why}"), 126)
}

/// Runs a part in a thread.
fn in_thread(part: Part, streams: Streams, interrupt: &Arc<AtomicBool>) -> Helper {
    let interrupt = Arc::clone(interrupt);
    std::thread::spawn(move || run_part(part, streams, &interrupt))
}

/// A part with its input and output, ready to start.
pub(super) enum Stage<'a> {
    /// A program with its name, and what [`Worker::Program`] keeps.
    Program(&'a str, Command, Option<PipeReader>),
    Own(Part, Streams),
}

/// Where a part reads and writes, if that is not the terminal.
pub(super) struct Streams {
    pub from: Option<Box<dyn Read + Send>>,
    pub to: Option<Box<dyn Write + Send>>,
    pub errors: Option<Box<dyn Write + Send>>,
}

/// Runs one of the shell's own commands.
pub(super) fn run_part(part: Part, streams: Streams, interrupt: &AtomicBool) -> Result<(), Failed> {
    let Some(mut errors) = streams.errors else {
        return perform(part, streams.from, streams.to, interrupt);
    };
    let done = perform(part, streams.from, streams.to, interrupt);
    done.map_err(|(message, status)| {
        if !message.is_empty() {
            // There is nowhere left to report a failure to write this.
            let _ = writeln!(errors, "error: {message}");
        }
        (String::new(), status)
    })
}

fn perform(
    part: Part,
    input: Option<Box<dyn Read + Send>>,
    out: Option<Box<dyn Write + Send>>,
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
                Some(input) => ("Pick", items::lines(input)),
                None => ("Files", items::files(false)),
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
        Part::Program(..) => Ok(()),
    }
}

pub(super) fn resolve(name: &str, env: &BTreeMap<String, String>) -> Result<PathBuf, Failed> {
    let path = env.get("PATH").map(String::as_str);
    find_program(name, path).ok_or_else(|| (format!("program `{name}` not found"), 127))
}
