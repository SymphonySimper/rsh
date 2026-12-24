//! What the shell remembers besides the language's variables, and how it runs
//! commands.

mod help;
mod running;

use std::collections::BTreeMap;
use std::io::{self, PipeReader, Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use rsh_core::{Failed, Host, Redirect, Step};

use crate::commands::{COMMANDS, FILES};
use crate::dirs::{Dirs, matching};
use crate::files;
use crate::finder;
use crate::history;
use crate::later::Later;
use crate::man;
use crate::project;
use crate::tasks::Tasks;
use help::{about_command, help, help_about};
use running::{Part, help_with, resolve, run_plain};

type Input = Option<Box<dyn Read + Send>>;
type Output = Option<Box<dyn Write + Send>>;
type Helper = JoinHandle<Result<(), Failed>>;

pub struct State {
    pub data: PathBuf,
    pub dirs: Dirs,
    pub later: Later,
    /// Set by Ctrl+C.
    pub interrupt: Arc<AtomicBool>,
    /// The status to leave with.
    pub exit: Option<i32>,
    /// The last failure has been shown, or needs no message.
    pub quiet: bool,
    previous: Option<PathBuf>,
    pub tasks: Tasks,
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
            quiet: false,
            previous: None,
            tasks: Tasks::default(),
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
                let items = finder::from_list(matching(dirs, &[]));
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

impl Host for State {
    fn run(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
        capture: bool,
    ) -> Result<String, Failed> {
        let done = |()| String::new();
        self.quiet = false;
        let mut steps = steps.to_vec();
        for step in &mut steps {
            step.external |= self.disabled.contains(&step.program);
        }
        if let ([step], false) = (steps.as_slice(), capture)
            && step.redirects.is_empty()
        {
            let own = COMMANDS.iter().any(|(name, ..)| *name == step.program);
            if own && !step.external && step.program != "pick" && !shows(&step.program, &step.args)
            {
                return self.own(&step.program, &step.args, env).map(done);
            }
        }
        for step in &mut steps {
            if step.program == "run" && !step.external && !wants_help(&step.args) {
                project::as_program(step)?;
            }
        }
        let steps = steps.as_slice();
        // Find every program before starting any.
        let alone = steps.len() == 1;
        let parts = steps.iter().enumerate();
        let parts = parts.map(|(i, step)| self.part(step, alone, i == 0, env));
        let parts = parts.collect::<Result<Vec<_>, _>>()?;
        if capture && parts.iter().all(|part| matches!(part, Part::Program(_))) {
            return rsh_core::run_steps(steps, true, env, true);
        }
        // Choosing needs the keyboard, which programs are given otherwise.
        let picks = parts.iter().any(|part| matches!(part, Part::Pick(_)));
        let mut output = None;
        let mut commands = Vec::new();
        let mut helpers: Vec<(Part, Input, Output)> = Vec::new();
        let mut input: Option<PipeReader> = None;
        let pipe = || io::pipe().map_err(|e| (format!("cannot make a pipe: {e}"), 1));
        for (i, (step, part)) in steps.iter().zip(parts).enumerate() {
            let from_file = step.redirects.iter().any(|(kind, _)| kind.is_input());
            let to_file = step.redirects.iter().any(|(kind, _)| !kind.is_input());
            let from = input.take().filter(|_| !from_file);
            let mut to = None;
            if i + 1 < steps.len() {
                let (reader, writer) = pipe()?;
                input = Some(reader);
                // With output in a file, the next one gets an empty pipe.
                to = (!to_file).then_some(writer);
            } else if capture && !to_file {
                let (reader, writer) = pipe()?;
                output = Some(reader);
                to = Some(writer);
            }
            if let Part::Program(mut command) = part {
                if let Some(from) = from {
                    command.stdin(from);
                }
                if let Some(to) = to {
                    command.stdout(to);
                }
                commands.push(command);
                continue;
            }
            let mut from = from.map(|from| Box::new(from) as Box<dyn Read + Send>);
            let mut to = to.map(|to| Box::new(to) as Box<dyn Write + Send>);
            for (kind, path) in &step.redirects {
                let file = rsh_core::open(*kind, path)?;
                match kind {
                    Redirect::Read => from = Some(Box::new(file)),
                    _ => to = Some(Box::new(file)),
                }
            }
            helpers.push((part, from, to));
        }

        if commands.is_empty() && helpers.len() == 1 && !capture {
            let results = helpers
                .into_iter()
                .map(|(part, from, to)| help_with(part, from, to, &self.interrupt));
            return self.settle(results.collect()).map(done);
        }
        let helpers: Vec<Helper> = helpers
            .into_iter()
            .map(|(part, from, to)| {
                let interrupt = Arc::clone(&self.interrupt);
                std::thread::spawn(move || help_with(part, from, to, &interrupt))
            })
            .collect();
        #[cfg(unix)]
        if self.attended && !commands.is_empty() && !capture && !picks {
            return self.start(commands, helpers).map(done);
        }
        let _ = picks;
        let result = run_plain(commands, helpers, output);
        // A program that fails has said why, unless nobody is looking.
        let told = !capture && self.attended;
        self.quiet = matches!(&result, Err((message, _)) if message.is_empty() || told && message.contains("` failed with status "));
        result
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

fn choose(
    title: &'static str,
    items: finder::Items,
    query: &str,
) -> Result<Option<String>, Failed> {
    let chosen = finder::choose(title, items, query);
    chosen.map_err(|e| (format!("cannot use the terminal: {e}"), 1))
}
