//! Starts a script from outside: checks it, reads its arguments and says what
//! went wrong. The script runner and the command `run` of the shell share it.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::bytecode::{Op, Program};
use crate::commands::Host;
use crate::compile::{closest, list};
use crate::diag::Diag;
use crate::entry::{Asked, Entry, suggest, table, wants_help};
use crate::value::Value;
use crate::vm::Vm;
use crate::{Outcome, check, check_loose, find_program, outcome};

/// The status of a script or arguments that did not pass the checks.
pub const NOT_VALID: i32 = 2;

/// The file with the commands of a project, which run in its directory.
pub const PROJECT: &str = "run.rsh";

/// A script and where it came from.
pub struct Source<'a> {
    /// The path, if it has one, and what messages call it.
    pub file: &'a str,
    pub text: &'a str,
    /// Not a file, but a few lines without a function around them.
    pub loose: bool,
}

/// Everything else that a script needs to start.
pub struct Launch<'a> {
    /// What was typed before the arguments, for the help.
    pub typed: &'a str,
    pub args: Vec<String>,
    pub out: Box<dyn Write + Send>,
    /// Shows each line of output at once.
    pub live: bool,
    pub env: BTreeMap<String, String>,
    pub interrupt: Arc<AtomicBool>,
    /// Runs programs, if this should not do it itself.
    pub host: Option<&'a mut dyn Host>,
}

impl Source<'_> {
    fn report(&self, diag: &Diag) {
        eprintln!("{}", diag.render(self.file, self.text));
    }

    /// Checks everything without running it.
    pub fn check(&self) -> i32 {
        let program = self.compile();
        let all = |program: &Program| (0..program.code.funcs.len() as u16).collect();
        match program {
            Some(program) if self.is_ready(&program, all(&program), None) => 0,
            _ => NOT_VALID,
        }
    }

    fn compile(&self) -> Option<Program> {
        let report = |diags: Vec<Diag>| diags.iter().for_each(|diag| self.report(diag));
        let check = if self.loose { check_loose } else { check };
        check(self.text).map_err(report).ok()
    }

    /// Whether the programs that these functions run are installed.
    fn is_ready(&self, program: &Program, funcs: Vec<u16>, path: Option<&str>) -> bool {
        let missing = missing_programs(program, funcs, path);
        missing.iter().for_each(|diag| self.report(diag));
        missing.is_empty()
    }

    /// Runs the script and returns its status.
    pub fn launch(&self, launch: Launch) -> i32 {
        let Some(program) = self.compile() else {
            return NOT_VALID;
        };
        if !self.loose && program.main.is_none() && program.entries.is_empty() {
            let file = self.file;
            eprintln!(
                "error: there is nothing to run in `{file}`: it has no `fn main` and no `pub fn`"
            );
            return NOT_VALID;
        }
        let file = Path::new(self.file);
        let dir = file
            .parent()
            .filter(|dir| file.ends_with(PROJECT) && !dir.as_os_str().is_empty());
        let before = dir.and_then(|_| std::env::current_dir().ok());
        let mut args = launch.args;
        let (func, values) = match choose(&program, launch.typed, &args, before.as_deref()) {
            Ok(Choice::Run(func, values)) => (func, values),
            Ok(Choice::Help(text)) => {
                let mut out = launch.out;
                // Whoever stops reading has seen enough.
                let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
                return 0;
            }
            Err(message) => {
                eprintln!("error: {message}");
                return NOT_VALID;
            }
        };
        let path = launch.env.get("PATH").map(String::as_str);
        if !self.is_ready(&program, vec![func], path) {
            return NOT_VALID;
        }
        if !args.is_empty() && !program.entries.is_empty() {
            args.remove(0);
        }
        if let Some(dir) = dir
            && let Err(message) = go(dir)
        {
            eprintln!("error: {message}");
            return 1;
        }
        let mut vm = Vm::new(
            &program,
            args,
            Arc::new(Mutex::new(launch.out)),
            launch.live,
        );
        vm.env = launch.env;
        vm.interrupt = launch.interrupt;
        vm.caller_dir = before.clone();
        // Not as it is, as that would have to last as long as what it came from.
        if let Some(host) = launch.host {
            vm.host = Some(host);
        }
        vm.load(values);
        let result = vm.start(func);
        let outcome = outcome(vm.finish_tasks(result));
        if let Some(before) = before {
            // If it is gone, there is nowhere to go back to.
            let _ = go(&before);
        }
        match outcome {
            Outcome::Done => 0,
            Outcome::Exit(code) => code,
            Outcome::Failed(diag, code) => {
                self.report(&diag);
                code
            }
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "a project's commands run in its directory, and the shell waits for them"
)]
fn go(dir: &Path) -> Result<(), String> {
    let result = std::env::set_current_dir(dir);
    result.map_err(|e| format!("cannot go to `{}`: {}", dir.display(), crate::reason(&e)))
}

enum Choice {
    /// A function and its arguments.
    Run(u16, Vec<Value>),
    Help(String),
}

/// Finds what the arguments ask for.
fn choose(
    program: &Program,
    typed: &str,
    args: &[String],
    from: Option<&Path>,
) -> Result<Choice, String> {
    let commands = &program.entries;
    let (entry, called, args) = match (args.split_first(), &program.main) {
        // It reads them itself, if it wants any.
        (_, Some(main)) if commands.is_empty() && main.params.is_empty() => {
            return Ok(Choice::Run(main.func, Vec::new()));
        }
        (_, Some(main)) if commands.is_empty() => (main, typed.to_owned(), args),
        (None, Some(main)) => return Ok(Choice::Run(main.func, Vec::new())),
        // Loose code.
        _ if commands.is_empty() => return Ok(Choice::Run(0, Vec::new())),
        (Some((name, rest)), _) if !wants_help(name) => {
            let Some(entry) = commands.iter().find(|e| e.name == *name) else {
                let elsewhere = |(other, _): &&(String, _)| other == name;
                if let Some((_, systems)) = program.elsewhere.iter().find(elsewhere) {
                    return Err(format!("`{name}` is only for {}", list(&systems.names())));
                }
                let mut message = format!("unknown command `{name}`");
                let names = commands.iter().map(|e| e.name.as_str());
                suggest(&mut message, "", closest(name, names));
                return Err(message);
            };
            (entry, format!("{typed} {name}"), rest)
        }
        _ => return Ok(Choice::Help(program.overview())),
    };
    Ok(match entry.ask(&called, args, from)? {
        Asked::Run(values) => Choice::Run(entry.func, values),
        Asked::Help(text) => Choice::Help(text),
    })
}

impl Program {
    /// The commands in it: each `pub fn`.
    pub fn commands(&self) -> &[Entry] {
        &self.entries
    }

    /// The commands, and what happens without one.
    fn overview(&self) -> String {
        let rows: Vec<_> = self.entries.iter().map(|e| (e.usage(), e)).collect();
        let rows = rows.iter().map(|(usage, e)| (&**usage, e.summary()));
        let mut out = table(rows);
        if let Some(main) = &self.main {
            let about = match main.summary() {
                "" => "it runs `main`",
                about => about,
            };
            out += &format!("\nWithout a command: {about}\n");
        }
        out
    }
}

/// Reports programs that these functions, or those they call, run and that
/// are not installed.
///
/// Paths are left out, as the script may create them itself.
fn missing_programs(program: &Program, mut funcs: Vec<u16>, path: Option<&str>) -> Vec<Diag> {
    let mut used = Vec::new();
    let mut at = 0;
    while let Some(func) = funcs.get(at) {
        for op in &program.code.funcs[*func as usize].code {
            match op {
                Op::Call { func, .. } | Op::Closure { func, .. } if !funcs.contains(func) => {
                    funcs.push(*func);
                }
                Op::Command { index, .. } => used.push(*index),
                _ => {}
            }
        }
        at += 1;
    }
    let mut seen: Vec<&str> = Vec::new();
    let mut missing = Vec::new();
    for (name, span, command) in &program.needs {
        let known = seen.contains(&name.as_str()) || name.contains(std::path::is_separator);
        if known || !used.contains(command) {
            continue;
        }
        seen.push(name);
        if find_program(name, path).is_none() {
            missing.push(
                Diag::new(*span, format!("program `{name}` is not installed")).help(format!(
                    "if it is optional, ask `program::has(\"{name}\")` first"
                )),
            );
        }
    }
    missing
}
