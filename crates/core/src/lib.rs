//! The rsh language: parsing, checking and running scripts.
//!
//! [`check`] parses a script, checks every type and produces a [`Program`],
//! which [`run`] runs. [`Source`] does all that is needed to start a script
//! from outside: it also looks for the programs that the script runs, and
//! turns arguments into values.

mod ask;
mod ast;
mod builtins;
mod bytecode;
mod choose;
mod commands;
mod compile;
mod diag;
pub mod duration;
mod entry;
mod exit;
pub mod facts;
pub mod files;
mod glob;
mod ids;
mod launch;
mod lexer;
mod map;
mod parser;
mod paths;
mod patterns;
mod pipes;
pub mod prompt;
pub mod reference;
mod session;
mod signatures;
mod sources;
mod systems;
mod tasks;
mod types;
mod value;
mod vm;
mod words;

use std::io::Write;
use std::sync::{Arc, Mutex};

pub use ast::{Redirect, Stream};
pub use bytecode::Program;
pub use choose::{find, next_words};
pub use commands::{
    Failed, Host, RUNNER, SCRIPT, Step, find_program, is_script, lossy, open, open_target, reason,
};
pub use compile::closest;
pub use diag::{Diag, Span};
pub use entry::Entry;
pub use exit::{End, Exit};
pub use launch::{Launch, NOT_VALID, PROJECT, Source};
pub use parser::{KEYWORDS, Link};
pub use pipes::{Pipe, Worker, wait};
pub use session::{Rejected, Session};
pub use sources::Sources;
pub use tasks::lock;

use compile::Form;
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
    check_as(src, Form::File)
}

/// The same for a few lines of code, which need no function around them.
pub fn check_loose(src: &str) -> Result<Program, Vec<Diag>> {
    check_as(src, Form::Loose)
}

/// The same for the configuration of the shell, which can use `shell`.
pub fn check_config(src: &str) -> Result<Program, Vec<Diag>> {
    check_as(src, Form::Config)
}

fn check_as(src: &str, form: Form) -> Result<Program, Vec<Diag>> {
    if u32::try_from(src.len()).is_err() {
        return Err(vec![Diag::new(Span::default(), "this script is too large")]);
    }
    let script = parser::parse(src).map_err(|diag| vec![diag])?;
    compile::compile(&script, form)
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
        Err(Halt::Panic(e)) => failed(e.message, e.pos, e.code),
    }
}
