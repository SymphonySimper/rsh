//! `run`: the commands of a project, which are the functions in `run.rsh`.

use std::collections::BTreeMap;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::sync::Arc;

use rsh_core::{Entry, Exit, Failed, Host, Launch, PROJECT, Source, Step, find, next_words};

use crate::complete::Item;
use crate::state::State;
use crate::{files, tasks};

/// Tells the program to only run a command of the project.
pub const FLAG: &str = "--run";

/// Finds the file here or in a directory above, and reads it.
#[expect(
    clippy::disallowed_methods,
    reason = "the user ran `run`, and completion asks from a thread"
)]
fn read() -> Result<(String, String), Failed> {
    let here = std::env::current_dir().map_err(|e| files::fail("find", "this directory", &e))?;
    let dirs = here.ancestors().enumerate();
    let mut paths = dirs.map(|(up, dir)| match up {
        // Shorter in messages.
        0 => PathBuf::from(PROJECT),
        _ => dir.join(PROJECT),
    });
    let Some(path) = paths.find(|path| path.is_file()) else {
        let message = format!("there is no `{PROJECT}` here or in a directory above");
        return Err((message, 1));
    };
    let text = std::fs::read_to_string(&path).map_err(|e| files::fail("read", &path, &e))?;
    Ok((path.display().to_string(), text))
}

/// Runs a command of the project in this process. Its programs get the
/// terminal from `state`, if there is one.
pub fn run(
    args: &[String],
    env: &BTreeMap<String, String>,
    state: Option<&mut State>,
) -> Result<(), Failed> {
    let (file, text) = read()?;
    let source = Source {
        file: &file,
        text: &text,
        loose: false,
    };
    let interrupt = state.as_ref().map(|state| Arc::clone(&state.interrupt));
    let mut programs = state.map(Programs);
    let stdout = io::stdout();
    let status = source.launch(Launch {
        typed: "run",
        args: args.to_vec(),
        live: stdout.is_terminal(),
        out: Box::new(stdout),
        env: env.clone(),
        interrupt: interrupt.unwrap_or_default(),
        host: programs.as_mut().map(|programs| programs as &mut dyn Host),
    });
    match status {
        0 => Ok(()),
        // It has said why.
        status => Err((String::new(), status)),
    }
}

/// The same as a program, for a pipe or a file: what it runs must write there
/// as well.
pub fn as_program(step: &mut Step) -> Result<(), Failed> {
    let program = tasks::this_program().map_err(|e| files::fail("find", "the shell", &e))?;
    step.program = program.display().to_string();
    step.args.insert(0, FLAG.to_owned());
    step.external = true;
    Ok(())
}

/// Runs programs for a script, which does not have the commands of the shell.
struct Programs<'a>(&'a mut State);

impl Host for Programs<'_> {
    fn line(&mut self, steps: &[Step], env: &BTreeMap<String, String>) -> Result<(), Failed> {
        self.0.line(steps, env)
    }

    fn status(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
    ) -> Result<Option<Exit>, Failed> {
        let exit = self.0.status(steps, env);
        if self.0.interrupted() {
            println!();
        }
        exit
    }

    fn ask(&mut self, question: &str) -> Result<Option<String>, Failed> {
        self.0.ask(question)
    }

    fn choose(&mut self, question: &str, items: Vec<String>) -> Result<Option<String>, Failed> {
        self.0.choose(question, items)
    }

    fn disable(&mut self, name: &str) -> Result<(), String> {
        self.0.disable(name)
    }
}

/// What can follow `run` and these arguments. `None` if that is a file, or not
/// known.
pub fn complete(args: &[String], word: &str) -> Option<Vec<Item>> {
    let (file, text) = read().ok()?;
    let source = Source {
        file: &file,
        text: &text,
        loose: false,
    };
    let program = source.program()?;
    arguments(program.commands(), args, word)
}

/// The same for commands that are known.
pub fn arguments(commands: &[Entry], args: &[String], word: &str) -> Option<Vec<Item>> {
    let next = next_words(commands, args);
    if !next.is_empty() && !word.starts_with('-') {
        let items = next.into_iter().map(|(name, about)| Item::new(name, about));
        return Some(items.collect());
    }
    let (command, used) = find(commands, args)?;
    let args = &args[used..];
    if let Some((option, _)) = word.split_once('=').filter(|_| word.starts_with('-')) {
        let args = [args, &[option.to_owned()]].concat();
        let choices = command.choices(&args)?.into_iter();
        return Some(
            choices
                .map(|c| Item::new(&format!("{option}={c}"), ""))
                .collect(),
        );
    }
    if word.starts_with('-') {
        let options = command
            .options()
            .map(|(name, about)| Item::new(&name, &about));
        return Some(
            options
                .chain([Item::new("--help", "Describe it")])
                .collect(),
        );
    }
    let choices = command.choices(args)?.into_iter();
    Some(choices.map(|choice| Item::new(choice, "")).collect())
}
