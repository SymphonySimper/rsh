//! Calling closures from built-ins.

use std::rc::Rc;

use crate::value::{Closure, Value};

use super::{Run, Vm};

/// Calls inside calls before giving up. These use the real stack.
const MAX_NESTED: u32 = 200;

impl<'p> Vm<'p> {
    /// Calls a closure from a built-in that uses registers up to `top`.
    pub fn call(&mut self, closure: &Rc<Closure>, arg: Option<Value>, top: usize) -> Run<Value> {
        self.reserve(top + 2);
        let mut own = top;
        if let Some(arg) = arg {
            self.regs[top] = arg;
            own += 1;
        }
        self.regs[own] = Value::Fn(Rc::clone(closure));
        self.execute_nested(closure.func, top)
    }

    /// Runs a function that has its arguments from the register `top`.
    pub(super) fn execute_nested(&mut self, func: u16, top: usize) -> Run<Value> {
        if self.nested == MAX_NESTED {
            return self.panic("functions are nested too deeply");
        }
        self.nested += 1;
        let pos = self.pos;
        let result = self.execute(func, top);
        self.pos = pos;
        self.nested -= 1;
        result
    }
}
