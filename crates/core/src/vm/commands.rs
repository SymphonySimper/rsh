//! `$(...)`, and lines that are commands.

use crate::bytecode::CommandPlan;
use crate::commands::{self, Failed, Step};
use crate::entry::Asked;
use crate::value::Value;

use super::{Run, Vm};

impl<'p> Vm<'p> {
    /// Runs a command that has its arguments from the register `from`. Those
    /// from `top` are free.
    pub(super) fn command(&mut self, plan: &CommandPlan, from: usize, top: usize) -> Run<Value> {
        let args = &self.regs[from..from + plan.args as usize];
        let result = commands::resolve(plan, args);
        // At the prompt, each `pub fn` is a command.
        if self.shell.is_some()
            && let Ok(steps) = &result
            && let Some(at) = steps.iter().find_map(|step| self.own(step))
        {
            return match steps.as_slice() {
                [step] if step.redirects.is_empty() && !plan.capture => {
                    self.call_own(at, &step.args, top)
                }
                _ => {
                    let name = &self.program.entries[at].name;
                    let message = format!("`{name}` is a function, which has no output for others");
                    Ok(self.failure(message, 2))
                }
            };
        }
        let result: Result<String, Failed> = result.and_then(|steps| match &mut self.host {
            Some(host) => host.run(&steps, &self.env, plan.capture),
            None => commands::run(&steps, plan.capture, &self.env, !self.in_task),
        });
        Ok(match result {
            Ok(text) => Value::str(text),
            Err((message, code)) => self.failure(message, code),
        })
    }

    /// The function that this runs, if any.
    fn own(&self, step: &Step) -> Option<usize> {
        let mut entries = self.program.entries.iter();
        entries.position(|entry| !step.external && entry.name == step.program)
    }

    fn call_own(&mut self, at: usize, args: &[String], top: usize) -> Run<Value> {
        let program = self.program;
        let entry = &program.entries[at];
        match entry.ask(&entry.name, args, None) {
            Ok(Asked::Run(values)) => {
                self.reserve(top + values.len());
                for (i, value) in values.into_iter().enumerate() {
                    self.regs[top + i] = value;
                }
                self.execute_nested(entry.func, top)
            }
            Ok(Asked::Help(text)) => {
                self.print(&Value::str(text.trim_end()))?;
                Ok(Value::Unit)
            }
            Err(message) => Ok(self.failure(message, 2)),
        }
    }
}
