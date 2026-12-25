//! What the shell remembers besides the language's variables, and how it runs
//! commands.

mod help;
mod running;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, PipeReader};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use rsh_core::{Exit, Failed, Host, Pipe, Step, is_script};

use crate::ask;
use crate::commands::{COMMANDS, FILES};
use crate::dirs::{Dirs, matching};
use crate::files;
use crate::finder;
use crate::history;
use crate::items;
use crate::later::Later;
use crate::man;
use crate::programs::Programs;
use crate::project;
use crate::tasks::Tasks;
use help::{about_command, help, help_about};
use running::{Part, Stage, Streams, resolve, run_part, run_plain};

type Helper = JoinHandle<Result<(), Failed>>;

pub struct State {
    pub data: PathBuf,
    pub dirs: Dirs,
    pub later: Later,
    /// Set by Ctrl+C.
    pub interrupt: Arc<AtomicBool>,
    /// The status to leave with.
    pub exit: Option<i32>,
    previous: Option<PathBuf>,
    pub tasks: Tasks,
    pub programs: Programs,
    /// The command that was not found, and its arguments.
    pub missing: RefCell<Option<(String, Vec<String>)>>,
    /// Whether the last command has left an empty screen.
    pub cleared: bool,
    /// Commands that the user does not want.
    pub disabled: Vec<String>,
    warned: bool,
    /// Whether there is a user to ask. Not in a task.
    pub attended: bool,
}

impl State {
    pub fn new(data: PathBuf, interrupt: Arc<AtomicBool>) -> Self {
        Self {
            dirs: Dirs::new(&data),
            later: Later::default(),
            data,
            interrupt,
            exit: None,
            previous: None,
            tasks: Tasks::default(),
            programs: Programs::default(),
            missing: RefCell::default(),
            cleared: false,
            disabled: Vec::new(),
            warned: false,
            attended: true,
        }
    }

    pub fn options_dir(&self) -> PathBuf {
        self.data.join("options")
    }

    /// Code that turns off the same commands in another shell.
    pub fn disabling(&self) -> String {
        let names = self.disabled.iter();
        names
            .map(|name| format!("shell::disable(\"{name}\");\n"))
            .collect()
    }

    pub fn interrupted(&self) -> bool {
        self.interrupt.load(Ordering::Relaxed)
    }

    /// The directories so far, with those still being saved.
    pub fn known_dirs(&self) -> io::Result<Vec<String>> {
        self.later.finish();
        self.dirs.load()
    }

    /// Remembers where the shell is, if the last line moved it.
    pub fn moved(&mut self, before: Option<PathBuf>) {
        let now = std::env::current_dir().ok();
        if let (Some(now), true) = (&now, now != before) {
            self.previous = before;
            if self.disabled.iter().any(|name| name == "z") {
                return;
            }
            let (dirs, now) = (self.dirs.clone(), now.clone());
            self.later.run(move || {
                // Not worth a message each time if the file cannot be written.
                let _ = dirs.add(&now);
                Ok(())
            });
        }
    }

    #[expect(clippy::disallowed_methods, reason = "the user ran `z`")]
    fn own(
        &mut self,
        name: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<(), Failed> {
        let bad = |message: String| Err((message, 2));
        let first = args.first().map(String::as_str);
        match name {
            "cd" => {
                let dir = match (first, args.len()) {
                    (None, _) => {
                        std::env::home_dir().ok_or(("there is no home directory".to_owned(), 1))?
                    }
                    (Some("-"), 1) => match self.previous.clone() {
                        Some(dir) => dir,
                        None => return bad("there is no directory to go back to".to_owned()),
                    },
                    (Some(dir), 1) => dir.into(),
                    _ => {
                        return bad("`cd` takes one directory: quote a name with spaces".to_owned());
                    }
                };
                go(dir)
            }
            "z" => {
                let Some(first) = first else {
                    return self.own("cd", args, env);
                };
                // What `cd` has just added may still be on its way to the file.
                self.later.finish();
                if args.len() == 1 && (first == "-" || std::path::Path::new(first).is_dir()) {
                    let before = std::env::current_dir().ok();
                    self.own("cd", args, env)?;
                    // Going somewhere else remembers it, but `z .` does not.
                    let here = std::env::current_dir().ok();
                    return match here.filter(|here| Some(here) == before.as_ref()) {
                        Some(here) => self.dirs.add(&here).map_err(dirs_failed),
                        None => Ok(()),
                    };
                }
                if matches!(first, "-d" | "--delete") {
                    return self.forget(&args[1..]);
                }
                if let Some(option) = args.iter().find(|arg| arg.starts_with('-')) {
                    return bad(format!(
                        "`z` does not know the option `{option}`: `z --help` shows those it has"
                    ));
                }
                let found = matching(self.dirs.load().map_err(dirs_failed)?, args);
                // Those on a drive that is not there now may come back.
                match found
                    .into_iter()
                    .find(|dir| std::path::Path::new(dir).is_dir())
                {
                    Some(dir) => {
                        println!("{dir}");
                        go(dir.into())
                    }
                    None => Err((format!("no directory matches `{}`", args.join(" ")), 1)),
                }
            }
            "tasks" => match args {
                [flag, id] if matches!(flag.as_str(), "-k" | "--kill") => {
                    if self.tasks.stop(id) {
                        Ok(())
                    } else {
                        no_task(id)
                    }
                }
                _ => bad("usage: tasks [[-k] number]".to_owned()),
            },
            "time" => bad("usage: time <command>".to_owned()),
            "run" => project::run(args, env, Some(self)),
            "learn" => self.learn(args, env),
            "exit" => {
                let status = match first.map(str::parse) {
                    None => 0,
                    Some(Ok(status)) => status,
                    Some(Err(_)) => return bad("the status must be a number".to_owned()),
                };
                let running = self.tasks.running();
                if running > 0 && !std::mem::replace(&mut self.warned, true) {
                    let message = format!("still running: {running}. `exit` again to stop them");
                    return Err((message, 1));
                }
                self.tasks.stop_all();
                self.exit = Some(status);
                Ok(())
            }
            _ => Err((format!("`{name}` is not a command"), 127)),
        }
    }

    /// Takes a directory off the list of `z`, asking which one unless it is
    /// written out.
    fn forget(&self, words: &[String]) -> Result<(), Failed> {
        let dirs = self.dirs.load().map_err(dirs_failed)?;
        let path = match words {
            [path] if dirs.contains(path) => path.clone(),
            _ if !self.attended => return no_keyboard("z -d"),
            _ => {
                if dirs.is_empty() {
                    return Err(("`z` does not know any directories yet".to_owned(), 1));
                }
                // With those that are gone, which `z --list` leaves out.
                let items = items::from_list(matching(dirs, &[]));
                choose("Forget a directory", items, &words.join(" "))?
                    .ok_or((String::new(), 130))?
            }
        };
        self.dirs.remove(&path).map_err(dirs_failed)?;
        println!("forgot {path}");
        Ok(())
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the user asked for the help of this program"
    )]
    fn learn(&mut self, args: &[String], env: &BTreeMap<String, String>) -> Result<(), Failed> {
        let Some((program, rest)) = args.split_first() else {
            return Err(("usage: learn <program> [command]".to_owned(), 2));
        };
        let path = resolve(program, env)?;
        if is_script(&path) {
            let message = format!("Tab reads `{}` itself", path.display());
            return Err((message, 2));
        }
        let output = Command::new(path)
            .args(rest)
            .arg("--help")
            .envs(env)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| files::fail("run", program, &e))?;
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text += &String::from_utf8_lossy(&output.stderr);
        let name = page_name(args);
        let learned = man::learn(&name, &text, &self.options_dir());
        match learned.map_err(|e| files::fail("write", &name, &e))? {
            (0, 0) => Err((
                format!("found no options in `{} --help`", args.join(" ")),
                1,
            )),
            (options, commands) => {
                println!("learned {options} options and {commands} commands");
                Ok(())
            }
        }
    }

    /// The output of commands that only show something.
    fn text(
        &self,
        name: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Option<Result<String, Failed>> {
        let mut out = String::new();
        if !shows(name, args) {
            return None;
        }
        if wants_help(args) {
            return about_command(name).map(Ok);
        }
        match name {
            "z" => {
                let dirs = match self.known_dirs() {
                    Ok(dirs) => dirs,
                    Err(e) => return Some(Err(dirs_failed(e))),
                };
                for dir in matching(dirs, &args[1..]) {
                    // Only paths, so that `z -l | pick` works. Whether they are
                    // still there is not checked, as a slow drive takes long.
                    out += &format!("{dir}\n");
                }
                if out.is_empty() {
                    let why = "no directory matches: `cd` adds those you go to";
                    return Some(Err((why.to_owned(), 1)));
                }
            }
            "tasks" => match args {
                [] => out = self.tasks.list(),
                [id, ..] => match self.tasks.output(id) {
                    Some(text) => out = text,
                    None => return Some(no_task(id)),
                },
            },
            "history" => {
                let details = match args {
                    [] => false,
                    [only] if matches!(only.as_str(), "-l" | "--list") => true,
                    _ => return Some(Err(("usage: history [-l]".to_owned(), 2))),
                };
                self.later.finish();
                let shown = history::show(&self.data, details);
                return Some(shown.map_err(|e| files::fail("read", "the history", &e)));
            }
            "which" => {
                for arg in args {
                    let own = COMMANDS
                        .iter()
                        .map(|c| c.0)
                        .chain(FILES.iter().map(|c| c.0));
                    if own.into_iter().any(|name| name == arg) && !self.disabled.contains(arg) {
                        out += &format!("{arg}: built in\n");
                        continue;
                    }
                    match resolve(arg, env) {
                        Ok(path) => out += &format!("{}\n", path.display()),
                        Err(e) => return Some(Err(e)),
                    }
                }
            }
            "help" if args.is_empty() => out += &help(&self.disabled),
            "help" => return Some(help_about(args)),
            _ => return None,
        }
        Some(Ok(out))
    }
}

impl State {
    /// Runs programs and commands of the shell, joined by pipes. `typed` if the
    /// user did so, and not code that they ran.
    fn run_all(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
        typed: bool,
    ) -> Result<Option<Exit>, Failed> {
        // Find every program before starting any.
        let alone = steps.len() == 1;
        let parts = steps.iter().enumerate();
        let parts = parts.map(|(i, step)| self.part(step, alone, i == 0, env));
        let parts = parts.collect::<Result<Vec<_>, _>>()?;
        if let ([step], [Part::Program(file, _)]) = (steps, parts.as_slice())
            && typed
            && step.redirects.is_empty()
            && is_script(file)
        {
            let done = project::run_script(file, &step.program, &step.args, env, self);
            return done.map(|()| None);
        }
        // Choosing needs the keyboard, which programs are given otherwise.
        let picks = parts.iter().any(|part| matches!(part, Part::Pick(_)));
        let programs = parts.iter().any(|part| matches!(part, Part::Program(..)));
        let mut stages = Vec::new();
        let mut input: Option<PipeReader> = None;
        for (i, (step, part)) in steps.iter().zip(parts).enumerate() {
            let from = input.take().filter(|_| !step.has_input());
            let (mut to, mut errors, mut kept) = (None, None, None);
            if i + 1 < steps.len() {
                let pipe = Pipe::new()?;
                input = Some(pipe.reader);
                if step.pipes_errors {
                    let writer = pipe.writer.try_clone();
                    errors = Some(writer.map_err(|e| (format!("cannot make a pipe: {e}"), 1))?);
                }
                // With output in a file, the next one gets an empty pipe.
                if !step.to_file() {
                    (to, kept) = (Some(pipe.writer), pipe.kept);
                }
            }
            if let Part::Program(_, mut command) = part {
                if let Some(from) = from {
                    command.stdin(from);
                }
                if let Some(to) = to {
                    command.stdout(to);
                }
                if let Some(errors) = errors {
                    command.stderr(errors);
                }
                stages.push(Stage::Program(&step.program, command, kept));
                continue;
            }
            let mut streams = Streams {
                from: from.map(|from| Box::new(from) as _),
                to: to.map(|to| Box::new(to) as _),
                errors: errors.map(|errors| Box::new(errors) as _),
            };
            for (kind, path) in &step.redirects {
                let file = rsh_core::open(*kind, path)?;
                if kind.is_input() {
                    streams.from = Some(Box::new(file));
                    continue;
                }
                if kind.has_errors() {
                    let file = file.try_clone();
                    let file = file.map_err(|e| files::fail("open", path, &e))?;
                    streams.errors = Some(Box::new(file));
                }
                if kind.has_output() {
                    streams.to = Some(Box::new(file));
                }
            }
            if alone {
                return run_part(part, streams, &self.interrupt).map(|()| None);
            }
            stages.push(Stage::Own(part, streams));
        }
        #[cfg(unix)]
        if self.attended && programs && !picks {
            return self.start(stages);
        }
        let _ = (picks, programs);
        run_plain(stages, &self.interrupt)
    }
}

impl Host for State {
    fn line(&mut self, steps: &[Step], env: &BTreeMap<String, String>) -> Result<(), Failed> {
        let mut steps = steps.to_vec();
        let last = steps.last().map(|step| step.program.as_str());
        self.cleared = matches!(last, Some("clear" | "reset"));
        for step in &mut steps {
            let option = step.args.first().is_some_and(|arg| arg.starts_with('-'));
            // Programs called `time` have options, which this one has not.
            let other = step.program == "time" && option && !wants_help(&step.args);
            step.external |= other || self.disabled.contains(&step.program);
        }
        if let [step] = steps.as_slice()
            && step.redirects.is_empty()
        {
            let own = COMMANDS.iter().any(|(name, ..)| *name == step.program);
            if own && !step.external && step.program != "pick" && !shows(&step.program, &step.args)
            {
                return self.own(&step.program, &step.args, env);
            }
        }
        for step in &mut steps {
            if step.program == "run" && !step.external && !wants_help(&step.args) {
                project::as_program(step)?;
            }
        }
        let Some(exit) = self.run_all(&steps, env, true)? else {
            return Ok(());
        };
        if !self.attended {
            return Err((exit.message(), exit.status()));
        }
        if exit.interrupted() {
            println!();
        }
        // It has said why.
        Err((String::new(), exit.status()))
    }

    fn status(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
    ) -> Result<Option<Exit>, Failed> {
        let exit = self.run_all(steps, env, false)?;
        if exit.as_ref().is_some_and(Exit::interrupted) {
            // Ctrl+C only reached the program, but is meant for all of it.
            self.interrupt.store(true, Ordering::Relaxed);
        }
        Ok(exit)
    }

    fn ask(&mut self, question: &str) -> Result<Option<String>, Failed> {
        if !self.attended {
            return no_keyboard("a question");
        }
        ask::line(question, &self.interrupt)
    }

    fn choose(&mut self, question: &str, items: Vec<String>) -> Result<Option<String>, Failed> {
        if !self.attended {
            return no_keyboard("a question");
        }
        ask::choose(question, items, &self.interrupt)
    }

    fn disable(&mut self, name: &str) -> Result<(), String> {
        let mut own = COMMANDS.iter().chain(&FILES).map(|(name, ..)| *name);
        if !own.any(|own| own == name) {
            return Err(format!("the shell has no command `{name}`"));
        }
        self.disabled.push(name.to_owned());
        Ok(())
    }
}

#[expect(clippy::disallowed_methods, reason = "this is `cd`")]
fn go(dir: PathBuf) -> Result<(), Failed> {
    std::env::set_current_dir(&dir).map_err(|e| files::fail("go to", &dir, &e))
}

/// `git commit` is described in `git-commit`.
pub fn page_name(words: &[String]) -> String {
    let names = words.iter().filter(|word| !word.starts_with('-'));
    let names: Vec<&str> = names
        .map(|word| word.rsplit(['/', '\\']).next().unwrap_or(word))
        .map(|word| word.trim_end_matches(".exe"))
        .collect();
    names.join("-")
}

fn wants_help(args: &[String]) -> bool {
    matches!(args, [only] if matches!(only.as_str(), "--help" | "-h"))
}

/// Whether one of the shell's own commands only shows something, so that its
/// output can go anywhere.
fn shows(name: &str, args: &[String]) -> bool {
    let first = args.first().map(String::as_str);
    match name {
        "which" | "help" | "history" => true,
        "z" if matches!(first, Some("-l" | "--list")) => true,
        "tasks" if !matches!(first, Some("-k" | "--kill")) => true,
        _ => wants_help(args) && COMMANDS.iter().any(|(own, ..)| *own == name),
    }
}

fn no_task<T>(id: &str) -> Result<T, Failed> {
    Err((format!("there is no task `{id}`: `tasks` lists them"), 1))
}

fn no_keyboard<T>(name: &str) -> Result<T, Failed> {
    Err((
        format!("`{name}` needs the keyboard, which a task does not have"),
        1,
    ))
}

fn dirs_failed(e: io::Error) -> Failed {
    files::fail("open", "the list of directories", &e)
}

fn choose(title: &'static str, items: items::Items, query: &str) -> Result<Option<String>, Failed> {
    let chosen = finder::choose(title, items, query);
    chosen.map_err(|e| (format!("cannot use the terminal: {e}"), 1))
}
