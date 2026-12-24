//! Runs lines one by one, keeping what they define. This is the language side
//! of the interactive shell.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::ast::{Block, Expr, ExprKind, Script};
use crate::bytecode::Variable;
use crate::commands::Host;
use crate::compile::compile_line;
use crate::diag::{Diag, Span};
use crate::parser::{Link, parse, parse_line};
use crate::reference;
use crate::tasks::Task;
use crate::types::Type;
use crate::value::Value;
use crate::vm::{Halt, Vm};
use crate::{Outcome, outcome};

/// A function or type that an earlier line defined.
struct Item {
    name: String,
    text: String,
    is_fn: bool,
}

#[derive(Default)]
pub struct Session {
    items: Vec<Item>,
    variables: Vec<Variable>,
    values: Vec<Value>,
    env: BTreeMap<String, String>,
    /// Still going when the line that started them ended.
    tasks: Vec<Arc<Task>>,
}

/// A line that did not pass its checks.
#[derive(Debug)]
pub struct Rejected {
    pub diags: Vec<Diag>,
    /// More input could fix it, so the shell should let the user go on.
    pub incomplete: bool,
}

impl From<Diag> for Rejected {
    fn from(diag: Diag) -> Self {
        Self {
            incomplete: diag.incomplete,
            diags: vec![diag],
        }
    }
}

impl Session {
    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// Failures of tasks that have ended, and that nobody waited for.
    pub fn failed_tasks(&mut self) -> Vec<String> {
        let mut failed = Vec::new();
        self.tasks.retain(|task| {
            if task.is_done() && !task.is_seen() {
                match task.wait(&AtomicBool::new(false)) {
                    Ok(Value::Err(e)) => failed.push(e.message.clone()),
                    Err(Halt::Panic { message, .. }) => failed.push(message),
                    _ => {}
                }
            }
            !task.is_done()
        });
        failed
    }

    /// Runs code, such as `let x = 1;`, and shows the value of its last part.
    pub fn code(
        &mut self,
        line: &str,
        out: Box<dyn Write + Send>,
        host: &mut dyn Host,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<Outcome, Rejected> {
        // Parse it alone first, so that errors point into the line.
        let script = parse(line)?;
        let text = |span: Span| line[span.start as usize..span.end as usize].to_owned();
        let functions = script.functions.iter().map(|f| (f.name, f.span, true));
        let structs = script.structs.iter().map(|s| (s.name, s.span, false));
        let enums = script.enums.iter().map(|e| (e.name, e.span, false));
        let mut new: Vec<_> = functions.chain(structs).chain(enums).collect();
        // Types keep their number, which values refer to, so they stay in order.
        new.sort_by_key(|(_, span, _)| span.start);

        let replaced = |item: &Item| {
            item.is_fn
                && new
                    .iter()
                    .any(|(name, _, is_fn)| *is_fn && name.text == item.name)
        };
        let mut before = String::new();
        for item in self.items.iter().filter(|item| !replaced(item)) {
            before.push_str(&item.text);
            before.push('\n');
        }
        let offset = before.len() as u32;
        let full = before + line;
        let script = parse(&full)?;
        let result = self.run(&script, offset, out, host, interrupt)?;

        let kept: Vec<Item> = new
            .iter()
            .map(|(name, span, is_fn)| Item {
                name: name.text.to_owned(),
                text: text(*span),
                is_fn: *is_fn,
            })
            .collect();
        self.items.retain(|item| {
            !(item.is_fn && kept.iter().any(|new| new.is_fn && new.name == item.name))
        });
        self.items.extend(kept);
        Ok(result)
    }

    /// Runs one command from `start` in the line. Returns how it is joined to
    /// the next one, and where that starts.
    #[allow(clippy::type_complexity)]
    pub fn command(
        &mut self,
        line: &str,
        start: usize,
        out: Box<dyn Write + Send>,
        host: &mut dyn Host,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<(Outcome, Option<(Link, usize)>), Rejected> {
        let (command, next) = parse_line(line, start)?;
        let span = Span::new(start, line.len());
        let mut before = String::new();
        for item in &self.items {
            before.push_str(&item.text);
            before.push('\n');
        }
        // `{f(x)}` in a command can use the session's functions.
        let mut script: Script = parse(&before)?;
        script.body = Block {
            span,
            stmts: Vec::new(),
            tail: Some(Box::new(Expr {
                span,
                kind: ExprKind::Command(command),
            })),
        };
        let outcome = self.run(&script, 0, out, host, interrupt)?;
        Ok((outcome, next))
    }

    /// Finds the commands of a line: where each starts, and how it depends on
    /// the one before it. Fails if any of them has a syntax error.
    pub fn split(line: &str) -> Result<Vec<(Link, usize)>, Rejected> {
        let mut found = vec![(Link::Always, 0)];
        let mut start = 0;
        while let (_, Some(next)) = parse_line(line, start)? {
            found.push(next);
            start = next.1;
        }
        Ok(found)
    }

    /// Whether more input could complete this code.
    pub fn is_incomplete(line: &str) -> bool {
        parse(line).is_err_and(|diag| diag.incomplete)
    }

    fn run(
        &mut self,
        script: &Script,
        offset: u32,
        out: Box<dyn Write + Send>,
        host: &mut dyn Host,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<Outcome, Rejected> {
        let program = compile_line(script, &self.variables).map_err(|mut diags| {
            // Mistakes in the line itself can cause others in what came before.
            if diags.iter().any(|d| d.span.start >= offset) {
                diags.retain(|d| d.span.start >= offset);
            }
            for diag in &mut diags {
                if diag.span.start < offset {
                    // A new version of a function no longer fits an old use.
                    diag.message = format!("in an earlier definition: {}", diag.message);
                }
                diag.span.start = diag.span.start.saturating_sub(offset);
                diag.span.end = diag.span.end.saturating_sub(offset);
            }
            Rejected {
                diags,
                incomplete: false,
            }
        })?;
        let mut vm = Vm::new(&program, Vec::new(), Arc::new(Mutex::new(out)), true);
        vm.env = std::mem::take(&mut self.env);
        vm.interrupt = Arc::clone(interrupt);
        vm.host = Some(host);
        vm.load(self.values.clone());
        let result = vm.run();
        self.env = std::mem::take(&mut vm.env);
        self.tasks.append(&mut vm.tasks);

        // After an early end some variables were never set, so keep the old.
        if matches!(result, Ok(ref value) if !matches!(value, Value::Err(_))) {
            let regs = program.variables.iter().map(|v| v.reg as usize);
            self.values = regs.map(|reg| vm.take(reg)).collect();
            drop(vm);
            self.variables = program.variables;
        }
        let mut outcome = outcome(result);
        if let Outcome::Failed(diag, _) = &mut outcome {
            diag.span.start = diag.span.start.saturating_sub(offset);
            diag.span.end = diag.span.start;
        }
        Ok(outcome)
    }

    // For completion

    pub fn is_variable(&self, name: &str) -> bool {
        self.variables.iter().any(|v| v.name == name)
    }

    pub fn variables(&self) -> impl Iterator<Item = &str> {
        self.variables.iter().map(|v| v.name.as_str())
    }

    /// Functions, both built in and defined earlier, and what they do.
    pub fn functions(&self) -> impl Iterator<Item = (&str, &str)> {
        let own = self.items.iter().filter(|item| item.is_fn);
        let own = own.map(|item| (item.name.as_str(), "your function"));
        let groups = reference::GROUPS.iter().filter(|g| g.owner.is_empty());
        let built_in = groups.flat_map(|group| group.items);
        built_in.map(|item| (item.name, item.summary())).chain(own)
    }

    /// The methods of a variable, and what they do.
    pub fn methods(&self, variable: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
        let found = self.variables.iter().find(|v| v.name == variable);
        let owner = reference::owner(found.map_or(&Type::Unknown, |v| &v.ty));
        let groups = reference::GROUPS.iter().filter(move |g| g.owner == owner);
        let items = groups.flat_map(|group| group.items);
        items.map(|item| (item.name, item.summary()))
    }
}
