//! The rsh language: parsing, checking and running scripts.
//!
//! A script goes through three steps. [`check`] parses it, checks every type
//! and produces a [`Program`]. [`missing_programs`] looks for the programs it
//! runs. Only then does [`run`] start it.

mod ast;
mod builtins;
mod bytecode;
mod commands;
mod compile;
mod diag;
pub mod files;
mod glob;
mod lexer;
mod parser;
mod paths;
mod patterns;
pub mod prompt;
pub mod reference;
mod session;
mod signatures;
mod tasks;
mod types;
mod value;
mod vm;

use std::io::Write;
use std::sync::{Arc, Mutex};

pub use ast::Redirect;
pub use bytecode::Program;
pub use commands::{Failed, Host, Step, find_program, open, open_target, reason, run as run_steps};
pub use diag::{Diag, Span};
pub use parser::Link;
pub use session::{Rejected, Session};

use value::Value;
use vm::{Halt, Vm};

/// How a script ended.
#[derive(Debug)]
pub enum Outcome {
    Done,
    /// The script asked to stop with this status.
    Exit(i32),
    /// The script failed, with a message and an exit status.
    Failed(Diag, i32),
}

/// Checks a script without running it. Fails with every mistake found.
pub fn check(src: &str) -> Result<Program, Vec<Diag>> {
    if u32::try_from(src.len()).is_err() {
        return Err(vec![Diag::new(Span::default(), "this script is too large")]);
    }
    let script = parser::parse(src).map_err(|diag| vec![diag])?;
    compile::compile(&script)
}

/// Reports programs the script runs that are not installed.
///
/// Paths are left out, as the script may create them itself.
pub fn missing_programs(program: &Program) -> Vec<Diag> {
    let mut seen: Vec<&str> = Vec::new();
    let mut missing = Vec::new();
    for (name, span) in &program.needs {
        if seen.contains(&name.as_str()) || name.contains(std::path::is_separator) {
            continue;
        }
        seen.push(name);
        if commands::find_program(name, None).is_none() {
            missing.push(
                Diag::new(*span, format!("program `{name}` is not installed")).help(format!(
                    "if it is optional, test `program::has(\"{name}\")` and run it as `$({{\"{name}\"}} ...)`"
                )),
            );
        }
    }
    missing
}

/// Runs a checked script. `live` shows each line of output at once.
pub fn run(
    program: &Program,
    args: Vec<String>,
    out: Box<dyn Write + Send>,
    live: bool,
) -> Outcome {
    let mut vm = Vm::new(program, args, Arc::new(Mutex::new(out)), live);
    let result = vm.run();
    outcome(vm.finish_tasks(result))
}

fn outcome(result: Result<Value, Halt>) -> Outcome {
    let failed = |message: String, pos: u32, code| {
        let span = Span {
            start: pos,
            end: pos,
        };
        Outcome::Failed(Diag::new(span, message), code)
    };
    match result {
        Ok(Value::Err(e)) => failed(e.message.clone(), e.pos, e.code),
        Ok(_) => Outcome::Done,
        Err(Halt::Exit(code)) => Outcome::Exit(code),
        Err(Halt::Panic { message, pos }) => failed(message, pos, 1),
    }
}
