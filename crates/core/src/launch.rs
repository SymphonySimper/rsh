//! Starts a script from outside: checks it, reads its arguments and says what
//! went wrong. The script runner and the command `run` of the shell share it.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::bytecode::{Op, Program};
use crate::choose::{Choice, choose};
use crate::commands::Host;
use crate::compile::{Form, compile};
use crate::diag::Diag;
use crate::entry::Asked;
use crate::parser::parse;
use crate::sources::{Sources, has_files};
use crate::vm::Vm;
use crate::{Outcome, check_as, find_program, outcome};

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
    /// Checks everything without running it.
    pub fn check(&self) -> i32 {
        let all = |program: &Program| (0..program.code.funcs.len() as u16).collect();
        match self.compile() {
            Ok((program, sources)) if is_ready(&program, &sources, all(&program), None) => 0,
            Ok(_) => NOT_VALID,
            Err(messages) => {
                eprint!("{messages}");
                NOT_VALID
            }
        }
    }

    /// The checked script, if nothing is wrong with it.
    pub fn program(&self) -> Option<Program> {
        self.compile().ok().map(|(program, _)| program)
    }

    /// Fails with all that is wrong.
    fn compile(&self) -> Result<(Program, Sources<'_>), String> {
        let form = if self.loose { Form::Loose } else { Form::File };
        let single = Sources::single(self.file, self.text);
        let (found, sources) = match parse(self.text) {
            Ok(script) if !self.loose && has_files(&script) => {
                let sources = Sources::read(self.file, self.text)?;
                (check_as(sources.text(), form), sources)
            }
            Ok(script) => (compile(&script, form), single),
            Err(diag) => (Err(vec![diag]), single),
        };
        let messages = |diags: Vec<Diag>| {
            let messages = diags.iter().map(|diag| sources.render(diag) + "\n");
            messages.collect::<String>()
        };
        let program = found.map_err(messages)?;
        Ok((program, sources))
    }

    /// Runs the script and returns its status.
    pub fn launch(&self, launch: Launch) -> i32 {
        let refuse = |message: String| {
            eprintln!("error: {message}");
            NOT_VALID
        };
        let (program, sources) = match self.compile() {
            Ok(compiled) => compiled,
            Err(messages) => {
                eprint!("{messages}");
                return NOT_VALID;
            }
        };
        let nothing = program.entries.is_empty() && program.elsewhere.is_empty();
        if !self.loose && program.main.is_none() && nothing {
            let file = self.file;
            return refuse(format!(
                "there is nothing to run in `{file}`: it has no `fn main` and no `pub fn`"
            ));
        }
        let mut args = launch.args;
        let choice = match choose(&program, launch.typed, &args) {
            Ok(choice) => choice,
            Err(message) => return refuse(message),
        };
        // Those of a project run in the directory of the file they are in.
        let project = Path::new(self.file).ends_with(PROJECT);
        let mut dir = None;
        let asked = match choice {
            Choice::Help(text) => Ok(Asked::Help(text)),
            Choice::Loose => Ok(Asked::Run(0, Vec::new())),
            Choice::Run(entry, called, used) => {
                args.drain(..used);
                let parent = sources.file_at(entry.at).parent().filter(|_| project);
                dir = parent.filter(|dir| !dir.as_os_str().is_empty());
                let from = dir.and_then(|_| std::env::current_dir().ok());
                match entry.params.is_empty() && program.entries.is_empty() {
                    // It reads them itself, if it wants any.
                    true => Ok(Asked::Run(entry.func, Vec::new())),
                    false => entry.ask(&called, &args, from.as_deref()),
                }
            }
        };
        let (func, values) = match asked {
            Ok(Asked::Run(func, values)) => (func, values),
            Ok(Asked::Help(text)) => {
                let mut out = launch.out;
                // Whoever stops reading has seen enough.
                let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
                return 0;
            }
            Err(message) => return refuse(message),
        };
        let path = launch.env.get("PATH").map(String::as_str);
        if !is_ready(&program, &sources, vec![func], path) {
            return NOT_VALID;
        }
        let before = dir.and_then(|_| std::env::current_dir().ok());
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
        vm.env = launch.env.into();
        vm.interrupt = launch.interrupt;
        vm.caller_dir = before;
        // Not as it is, as that would have to last as long as what it came from.
        if let Some(host) = launch.host {
            vm.host = Some(host);
        }
        vm.load(values);
        let result = vm.start(func);
        let outcome = outcome(vm.finish_tasks(result));
        // The script may also have left it by itself.
        if let Some(before) = &vm.caller_dir {
            // If it is gone, there is nowhere to go back to.
            let _ = go(before);
        }
        match outcome {
            Outcome::Done => 0,
            Outcome::Exit(code) => code,
            Outcome::Failed(diag, code) => {
                eprintln!("{}", sources.render(&diag));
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

/// Whether the programs that these functions run are installed.
fn is_ready(program: &Program, sources: &Sources, funcs: Vec<u16>, path: Option<&str>) -> bool {
    let missing = missing_programs(program, funcs, path);
    for diag in &missing {
        eprintln!("{}", sources.render(diag));
    }
    missing.is_empty()
}

/// Reports programs that these functions, or those they call, run and that
/// are not installed.
///
/// Paths are left out, as the script may create them itself.
fn missing_programs(program: &Program, funcs: Vec<u16>, path: Option<&str>) -> Vec<Diag> {
    let mut used = Vec::new();
    for func in program.code.reach(funcs) {
        let code = &program.code.funcs[func as usize].code;
        used.extend(code.iter().filter_map(|op| match op {
            Op::Command { index, .. } => Some(*index),
            _ => None,
        }));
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
