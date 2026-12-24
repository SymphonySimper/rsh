//! What a script prints, and the end of its tasks.

use std::io::Write;

use crate::value::Value;

use super::{Halt, Run, Vm};

impl<'p> Vm<'p> {
    pub fn print(&mut self, value: &Value) -> Run<()> {
        match value {
            Value::Str(text) => self.lines.extend_from_slice(text.as_bytes()),
            value => {
                let mut text = String::new();
                value.show(&self.program.code.shapes, &mut text);
                self.lines.extend_from_slice(text.as_bytes());
            }
        }
        self.lines.push(b'\n');
        if self.live || self.lines.len() >= LINES {
            self.flush()
        } else {
            Ok(())
        }
    }

    pub fn flush(&mut self) -> Run<()> {
        if self.lines.is_empty() {
            return Ok(());
        }
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let written = out.write_all(&self.lines).and_then(|()| out.flush());
        drop(out);
        self.lines.clear();
        self.written(written)
    }

    fn written(&self, result: std::io::Result<()>) -> Run<()> {
        match result {
            Ok(()) => Ok(()),
            // Whoever read the output is gone, as in `rsh-run x.rsh | head`.
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Err(Halt::Exit(141)),
            Err(e) => self.panic(format!("cannot write output: {e}")),
        }
    }

    /// Waits for tasks that are still going, unless there is a reason to stop.
    /// A failure that nobody asked about becomes the result.
    pub fn finish_tasks(&mut self, result: Run<Value>) -> Run<Value> {
        let value = result?;
        if !matches!(value, Value::Err(_)) {
            for task in std::mem::take(&mut self.tasks) {
                let seen = task.is_seen();
                let end = task.wait(&self.interrupt);
                if !seen && matches!(end, Ok(Value::Err(_)) | Err(_)) {
                    return end;
                }
            }
        }
        Ok(value)
    }
}

/// Output is written once it is this long, or somebody needs it.
const LINES: usize = 8 << 10;
