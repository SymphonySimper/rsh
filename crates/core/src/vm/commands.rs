//! Commands: as values, and as lines at the prompt.

use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::ast::{Redirect, Stream};
use crate::bytecode::CommandPlan;
use crate::choose::{Choice, choose};
use crate::commands::{self, Step};
use crate::entry::Asked;
use crate::exit::Exit;
use crate::ids::Builtin as B;
use crate::signatures::OUTPUT_SHAPE;
use crate::value::{Data, Other, Value};
use crate::words;

use super::{Halt, Run, Vm, typed};

impl<'p> Vm<'p> {
    /// Makes a command that has its arguments from the register `from`, or
    /// runs it if it is a line. The registers from `top` are free.
    pub(super) fn command(&mut self, plan: &CommandPlan, from: usize, top: usize) -> Run<Value> {
        let args = &self.regs[from..from + plan.args as usize];
        let steps = match words::resolve(plan, args) {
            Ok(steps) if plan.line => steps,
            Ok(steps) => return Ok(Value::Command(steps.into())),
            Err((message, _)) if !plan.line => return self.panic(message),
            Err((message, code)) => return Ok(self.failure(message, code)),
        };
        self.flush()?;
        // Each `pub fn` is a command.
        let own = |step: &&Step| {
            let mut entries = self.program.entries.iter();
            !step.external && entries.any(|e| e.words().next() == Some(&step.program))
        };
        if let Some(step) = steps.iter().find(own) {
            return match steps.as_slice() {
                [step] if step.redirects.is_empty() => self.call_own(step, top),
                _ => {
                    let name = &step.program;
                    let message = format!("`{name}` is a function, which has no output for others");
                    Ok(self.failure(message, 2))
                }
            };
        }
        let result = match &mut self.host {
            Some(host) => host.line(&steps, &self.env),
            None => Ok(()),
        };
        self.stop_if_interrupted()?;
        Ok(match result {
            Ok(()) => Value::Unit,
            Err((message, code)) => self.failure(message, code),
        })
    }

    fn stop_if_interrupted(&self) -> Run<()> {
        if self.interrupt.load(Ordering::Relaxed) {
            return Err(Halt::Exit(130));
        }
        Ok(())
    }

    /// The methods of `Command`, `ExitStatus` and `Output`, with the arguments
    /// in the registers from `base`.
    pub fn command_method(&mut self, id: B, base: usize) -> Run<Value> {
        let recv = self.take(base);
        if let Value::Other(other) = &recv
            && let Other::Exit(exit) = &**other
        {
            return Ok(match (id, exit) {
                (B::ExitSuccess, exit) => Value::Bool(exit.is_none()),
                (B::ExitCode, exit) => match exit.as_ref().map_or(Some(0), Exit::code) {
                    Some(code) => Value::Int(code.into()),
                    None => Value::None,
                },
                (_, Some(exit)) => self.failure(exit.message(), exit.status()),
                (_, None) => Value::Unit,
            });
        }
        Ok(match (id, recv) {
            (B::OutputOk, Value::Data(output)) => self.output_ok(output),
            (_, Value::Command(steps)) => self.with_command(id, steps, base)?,
            _ => unreachable!("the checker knows the type"),
        })
    }

    /// Says what the program has said about it.
    fn output_ok(&self, output: Rc<Data>) -> Value {
        let [Value::Other(status), _, Value::Str(errors), _] = output.fields.as_slice() else {
            return Value::Data(output);
        };
        let Other::Exit(Some(exit)) = &**status else {
            return Value::Data(output);
        };
        let mut message = exit.message();
        let errors = errors.trim();
        if !errors.is_empty() {
            message.push(':');
            message.push(if errors.contains('\n') { '\n' } else { ' ' });
            message.push_str(errors);
        }
        self.failure(message, exit.status())
    }

    /// Stops the script if no system can have this environment variable.
    pub fn check_variable(&self, name: &str, value: &str) -> Run<()> {
        if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
            return self.panic(format!("`{name}` cannot be set as an environment variable"));
        }
        Ok(())
    }

    fn with_command(&mut self, id: B, mut steps: Rc<Vec<Step>>, base: usize) -> Run<Value> {
        let mut text = |i: usize| typed!(self.take(base + i), Str).to_string();
        match id {
            B::CommandStatus => return self.run_command(&steps),
            B::CommandOutput => return self.read_command(&steps),
            B::CommandEnv => {
                let (name, value) = (text(1), text(2));
                self.check_variable(&name, &value)?;
                for step in Rc::make_mut(&mut steps) {
                    step.env.push((name.clone(), value.clone()));
                }
            }
            B::CommandDir => {
                let dir = text(1);
                for step in Rc::make_mut(&mut steps) {
                    step.dir = Some(dir.clone());
                }
            }
            B::CommandPipe => {
                let next = typed!(self.take(base + 1), Command);
                if steps.last().is_some_and(Step::to_file) {
                    return self.panic("nothing is left for the pipe: the output goes to a file");
                }
                if next.first().is_some_and(Step::has_input) {
                    let name = &next[0].program;
                    return self.panic(format!("`{name}` cannot read from a pipe and its input"));
                }
                Rc::make_mut(&mut steps).extend_from_slice(&next);
            }
            B::CommandInput => {
                let input = (Redirect::Text, text(1));
                if let Some(step) = Rc::make_mut(&mut steps).first_mut() {
                    step.redirect(input);
                }
            }
            _ => {
                let write = id == B::CommandWrite;
                let kind = if write {
                    Redirect::Write(Stream::Output)
                } else {
                    Redirect::Append(Stream::Output)
                };
                let file = (kind, text(1));
                if let Some(step) = Rc::make_mut(&mut steps).last_mut() {
                    step.redirect(file);
                }
            }
        }
        Ok(Value::Command(steps))
    }

    fn run_command(&mut self, steps: &[Step]) -> Run<Value> {
        self.flush()?;
        let result = match &mut self.host {
            Some(host) => host.status(steps, &self.env),
            None => commands::status(steps, &self.env, !self.in_task),
        };
        self.stop_if_interrupted()?;
        Ok(match result {
            Ok(exit) => Other::Exit(exit).into(),
            Err((message, code)) => self.failure(message, code),
        })
    }

    fn read_command(&mut self, steps: &[Step]) -> Run<Value> {
        self.flush()?;
        let start = Instant::now();
        let result = commands::output(steps, &self.env);
        let elapsed = start.elapsed();
        self.stop_if_interrupted()?;
        let output = match result {
            Ok(output) => output,
            Err((message, code)) => return Ok(self.failure(message, code)),
        };
        let fields = vec![
            Other::Exit(output.exit).into(),
            Value::str(output.stdout),
            Value::str(output.stderr),
            Other::Duration(elapsed).into(),
        ];
        let shape = OUTPUT_SHAPE;
        Ok(Value::Data(Rc::new(Data { shape, fields })))
    }

    fn call_own(&mut self, step: &Step, top: usize) -> Run<Value> {
        let program = self.program;
        let words = [std::slice::from_ref(&step.program), &step.args].concat();
        let asked = choose(program, "", &words).and_then(|choice| match choice {
            Choice::Run(entry, called, used) => entry.ask(&called, &words[used..], None),
            Choice::Loose => Ok(Asked::Run(0, Vec::new())),
            Choice::Help(text) => Ok(Asked::Help(text)),
        });
        match asked {
            Ok(Asked::Run(func, values)) => {
                self.reserve(top + values.len());
                for (i, value) in values.into_iter().enumerate() {
                    self.regs[top + i] = value;
                }
                self.execute_nested(func, top)
            }
            Ok(Asked::Help(text)) => {
                self.print(&Value::str(text.trim_end()))?;
                Ok(Value::Unit)
            }
            Err(message) => Ok(self.failure(message, 2)),
        }
    }
}
